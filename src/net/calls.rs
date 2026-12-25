//! Calls on the network side: placing, answering and ending them through whatsapp-rust's
//! voip, and what happens to them, for the UI. One call at a time, like the phone.

use super::{Conn, Net, jid_str, learn_lid};
use crate::call::Ends;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel;
use whatsapp_rust::prelude::*;
use whatsapp_rust::voip::{CallHandle, VideoFrame, VideoState, VideoUpgradeToken};
use whatsapp_rust::wacore::types::call::{CallAction, CallEndedElsewhere, IncomingCall, MissedCall};
use whatsapp_rust::wacore::voip_control::{CallEvent, CallPhase};

/// Where a call is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Calling,
    Ringing,
    Connecting,
    Active,
}

/// How a call ended, for its line in the chat.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// It was on, and one side hung up.
    Done,
    Declined,
    NoAnswer,
    Failed(String),
}

/// What the UI hears about calls.
pub enum CallNet {
    /// Someone is calling (`from` is their chat; `group` the group a group call is in).
    Incoming { id: String, from: String, group: Option<String>, video: bool },
    /// The call you started has its id.
    Placed { id: String },
    Phase { id: String, phase: Phase },
    /// The other person's camera: on or off, or they ask to turn the call into a video call.
    PeerVideo { on: bool, asks: bool },
    Ended { id: String, end: End },
    /// A call that rang here and wasn't answered (`from` is their chat).
    Missed { id: String, from: String, video: bool },
    /// Answered or declined on another of your devices.
    Elsewhere { id: String, answered: bool },
    /// Placing or answering didn't work.
    Failed { error: String },
}

/// A call's video: encoded H.264 from the camera, and where the other person's goes.
pub struct VideoEnds {
    pub source: async_channel::Receiver<Vec<u8>>,
    pub sink: async_channel::Sender<VideoFrame>,
}

#[derive(Default)]
struct Calls {
    /// Ringing here and not answered yet, by call id.
    ringing: HashMap<String, IncomingCall>,
    /// The call that's on.
    live: Option<CallHandle>,
    /// Outgoing calls the other side declined.
    declined: Vec<String>,
    /// The other side asked for video; this answers that request.
    video_ask: Option<VideoUpgradeToken>,
    /// Video was on at some point (turning it on again is a resume then).
    video_started: bool,
    /// Hung up before the call you're making had started: end it as soon as it has.
    cancel: bool,
}

static CALLS: LazyLock<Mutex<Calls>> = LazyLock::new(Default::default);

/// How long a call you make rings before giving up, as the phone does.
const RING_FOR: Duration = Duration::from_secs(50);

fn calls() -> std::sync::MutexGuard<'static, Calls> {
    CALLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Standard Opus unless `WRS_CALL_CODEC=mlow` (WhatsApp's own codec, built into the library).
fn use_mlow() -> bool {
    std::env::var("WRS_CALL_CODEC").is_ok_and(|v| v.eq_ignore_ascii_case("mlow"))
}

fn friendly(e: impl std::fmt::Display) -> String {
    let e = e.to_string();
    log::warn!("call: {e}");
    if e.contains("no resolvable devices") {
        "Couldn't reach them on WhatsApp.".into()
    } else if e.contains("timed out") {
        "WhatsApp didn't answer. Check your connection.".into()
    } else if e.contains("not connected") || e.contains("NotConnected") {
        "Not connected to WhatsApp right now.".into()
    } else {
        format!("The call didn't work ({e}).")
    }
}

impl Conn {
    fn emit_call(&self) -> impl Fn(CallNet) + Clone + Send + Sync + 'static {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        move |c| {
            let _ = tx.send(Net::Call(c));
            wake();
        }
    }

    /// Calls `peer` (a person's chat), with video when `video` is given.
    pub fn place_call(&self, peer: String, ends: Ends, video: Option<VideoEnds>) {
        let emit = self.emit_call();
        let Some(client) = self.client() else {
            emit(CallNet::Failed { error: "Not connected to WhatsApp right now.".into() });
            return;
        };
        calls().cancel = false;
        self.rt.spawn(async move {
            let r = async {
                let j: Jid = peer.parse().map_err(|_| "That isn't a WhatsApp number.".to_string())?;
                log::info!("call: calling a {:?} address, video {}, {}", j.server, video.is_some(), if use_mlow() { "MLOW" } else { "Opus" });
                let voip = client.voip();
                let b = voip.call(&j);
                let b = if use_mlow() { b.audio(ends.mic, ends.speaker) } else { b.audio_opus(ends.mic, ends.speaker) };
                calls().video_started = video.is_some();
                let b = match video {
                    Some(v) => b.video(v.source, v.sink),
                    None => b,
                };
                b.start().await.map_err(friendly)
            }
            .await;
            match r {
                Ok(h) => {
                    log::info!("call {}: offer sent", h.call_id());
                    if !keep(&h) {
                        // you hung up while it was starting: don't leave their phone ringing
                        let _ = h.terminate().await;
                        return;
                    }
                    emit(CallNet::Placed { id: h.call_id().to_string() });
                    watch(h, true, emit).await;
                }
                Err(error) => emit(CallNet::Failed { error }),
            }
        });
    }

    /// Answers the call ringing with this id.
    pub fn answer_call(&self, id: String, ends: Ends, video: Option<VideoEnds>) {
        let emit = self.emit_call();
        let Some(client) = self.client() else { return };
        let Some(incoming) = calls().ringing.remove(&id) else {
            emit(CallNet::Failed { error: "That call has ended.".into() });
            return;
        };
        calls().cancel = false;
        self.rt.spawn(async move {
            log::info!("call {id}: answering, video {}", video.is_some());
            let voip = client.voip();
            let b = voip.accept(&incoming);
            let b = if use_mlow() { b.audio(ends.mic, ends.speaker) } else { b.audio_opus(ends.mic, ends.speaker) };
            calls().video_started = video.is_some();
            let b = match video {
                Some(v) => b.video(v.source, v.sink),
                None => b,
            };
            match b.start().await {
                Ok(h) => {
                    if keep(&h) {
                        watch(h, false, emit).await;
                    } else {
                        let _ = h.terminate().await;
                    }
                }
                Err(e) => {
                    emit(CallNet::Failed { error: friendly(e) });
                    emit(CallNet::Ended { id, end: End::Failed(String::new()) });
                }
            }
        });
    }

    pub fn decline_call(&self, id: String) {
        let Some(client) = self.client() else { return };
        let Some(incoming) = calls().ringing.remove(&id) else { return };
        self.rt.spawn(async move {
            if let Err(e) = client.voip().reject(&incoming).await {
                log::warn!("call: couldn't decline: {e}");
            }
        });
    }

    /// Ends the call that's on (or stops one you're making from ringing).
    pub fn hang_up(&self) {
        let live = {
            let mut c = calls();
            let h = c.live.take();
            c.cancel = h.is_none();
            h
        };
        let Some(h) = live else { return };
        self.rt.spawn(async move {
            let _ = h.terminate().await;
        });
    }

    pub fn mute_call(&self, on: bool) {
        let Some(h) = calls().live.clone() else { return };
        self.rt.spawn(async move {
            if let Err(e) = h.set_muted(on).await {
                log::warn!("call: mute: {e}");
            }
        });
    }

    /// Turns your camera on in the call (answering the other side's request if there is
    /// one), or off with `None`.
    pub fn call_video(&self, video: Option<VideoEnds>) {
        let emit = self.emit_call();
        let Some(h) = calls().live.clone() else { return };
        let (ask, started) = {
            let mut c = calls();
            (c.video_ask.take(), c.video_started)
        };
        self.rt.spawn(async move {
            let on = video.is_some();
            let r = match (video, ask) {
                (Some(v), Some(token)) => h.accept_video(token, v.source, v.sink).await,
                (Some(v), None) if started => h.resume_video(v.source, v.sink).await,
                (Some(v), None) => h.start_video(v.source, v.sink).await,
                (None, _) => h.stop_video().await,
            };
            match r {
                Ok(()) if on => calls().video_started = true,
                Ok(()) => {}
                Err(e) => emit(CallNet::Failed { error: friendly(e) }),
            }
        });
    }

}

/// Makes a call that just started the one that's on, unless you hung up while it was
/// starting (then false, and it should be ended).
fn keep(h: &CallHandle) -> bool {
    let mut c = calls();
    if std::mem::take(&mut c.cancel) {
        return false;
    }
    c.live = Some(h.clone());
    true
}

/// Follows a call until it ends, telling the UI where it is.
async fn watch(h: CallHandle, outgoing: bool, emit: impl Fn(CallNet)) {
    let id = h.call_id().to_string();
    let mut events = h.take_events();
    let started = Instant::now();
    let (mut last, mut active, mut failed) = (None, false, None::<String>);
    enum Step {
        Ended,
        Event(Option<CallEvent>),
        Tick,
    }
    loop {
        let next = async {
            match events.as_mut() {
                Some(e) => e.recv().await.ok(),
                None => std::future::pending().await,
            }
        };
        let step = tokio::select! {
            _ = h.wait_ended() => Step::Ended,
            e = next => Step::Event(e),
            _ = tokio::time::sleep(Duration::from_millis(200)) => Step::Tick,
        };
        match step {
            Step::Ended => break,
            Step::Event(None) => events = None,
            Step::Event(Some(e)) => on_event(&id, e, &mut failed, &emit),
            Step::Tick => {}
        }
        // our decoder lost its place: a whole picture, please
        if crate::camera::take_peer_keyframe() {
            h.request_peer_keyframe(whatsapp_rust::voip::KeyframeUrgency::Coalesced);
        }
        let phase = match h.phase() {
            None | Some(CallPhase::Ended) => break,
            Some(CallPhase::Active) => Some(Phase::Active),
            Some(_) if h.media_connected() => Some(Phase::Active),
            Some(CallPhase::Connecting) => Some(Phase::Connecting),
            Some(CallPhase::Ringing) => Some(if outgoing { Phase::Ringing } else { Phase::Connecting }),
            Some(CallPhase::Calling) => Some(Phase::Calling),
            Some(_) => last,
        };
        if phase != last {
            if let Some(p) = phase {
                log::info!("call {id}: {p:?}");
                active |= p == Phase::Active;
                emit(CallNet::Phase { id: id.clone(), phase: p });
            }
            last = phase;
        }
        if outgoing && !active && started.elapsed() > RING_FOR {
            log::info!("call {id}: nobody answered in {RING_FOR:?}");
            let _ = h.terminate().await;
            emit(CallNet::Ended { id: id.clone(), end: End::NoAnswer });
            clear(&id);
            return;
        }
    }
    // why a call failed is queued just before it ends, so the end can win the race above
    if let Some(ev) = events.as_mut() {
        while let Ok(e) = ev.try_recv() {
            on_event(&id, e, &mut failed, &emit);
        }
    }
    let declined = calls().declined.contains(&id);
    let end = match failed {
        Some(e) if !active => End::Failed(e),
        _ if active => End::Done,
        _ if declined => End::Declined,
        _ => End::NoAnswer,
    };
    log::info!("call {id}: ended ({end:?})");
    emit(CallNet::Ended { id: id.clone(), end });
    clear(&id);
}

/// One of a call's events: video changes go to the UI, a failure is kept for the end.
fn on_event(id: &str, e: CallEvent, failed: &mut Option<String>, emit: &impl Fn(CallNet)) {
    if !matches!(e, CallEvent::RtcpReceived { .. } | CallEvent::ForeignAudio(_) | CallEvent::ForeignGroupAudio(_) | CallEvent::VideoKeyframeNeeded) {
        log::info!("call {id}: {e:?}");
    }
    match e {
        CallEvent::PeerVideoStateChanged { state, upgrade_token, .. } => match state {
            VideoState::Enabled | VideoState::UpgradeAccept => emit(CallNet::PeerVideo { on: true, asks: false }),
            VideoState::UpgradeRequest | VideoState::UpgradeRequestV2 => {
                calls().video_ask = upgrade_token;
                emit(CallNet::PeerVideo { on: false, asks: true });
            }
            VideoState::Disabled | VideoState::Stopped | VideoState::Paused | VideoState::UpgradeCancel | VideoState::UpgradeCancelByTimeout => {
                calls().video_ask = None;
                emit(CallNet::PeerVideo { on: false, asks: false });
            }
            _ => {}
        },
        CallEvent::VideoKeyframeNeeded => crate::camera::want_keyframe(),
        CallEvent::MediaSetupFailed(e) => *failed = Some(e),
        CallEvent::RelayAllocateFailed(code) => *failed = Some(format!("the call server refused it ({code})")),
        CallEvent::RelayAllocateTimedOut => *failed = Some("the call server didn't answer".into()),
        CallEvent::AudioSilent { dominant_reason, .. } => log::warn!("call: no sound coming through ({dominant_reason:?})"),
        _ => {}
    }
}

fn clear(id: &str) {
    let mut c = calls();
    if c.live.as_ref().is_some_and(|h| h.call_id() == id) {
        c.live = None;
    }
    c.declined.retain(|d| d != id);
    c.video_ask = None;
    c.video_started = false;
}

/// The chat of whoever an offer is from: their phone number when the offer has it.
fn caller(action: &CallAction, from: &Jid) -> Jid {
    match action {
        CallAction::Offer { caller_pn: Some(pn), .. } => pn.clone(),
        CallAction::Offer { call_creator, .. } => call_creator.clone(),
        _ => from.clone(),
    }
}

/// Call stanzas from the library.
pub(super) async fn on_incoming(c: &IncomingCall, client: &Client, emit: &(impl Fn(Net) + Clone)) {
    match &c.action {
        CallAction::Offer { call_id, is_video, group_jid, .. } => {
            log::info!("call {call_id}: incoming, video {is_video}, group {}, offline {}", group_jid.is_some(), c.offline);
            let who = caller(&c.action, &c.from);
            learn_lid(client, &who, emit).await;
            calls().ringing.insert(call_id.clone(), c.clone());
            // an offer replayed after being offline rang while you were away: it comes back
            // as a missed call
            if c.offline {
                return;
            }
            emit(Net::Call(CallNet::Incoming { id: call_id.clone(), from: jid_str(&who), group: group_jid.as_ref().map(jid_str), video: *is_video }));
        }
        CallAction::Reject { call_id, .. } => {
            log::info!("call {call_id}: declined by them");
            calls().declined.push(call_id.clone());
        }
        _ => {}
    }
}

pub(super) async fn on_missed(m: &MissedCall, client: &Client, emit: &(impl Fn(Net) + Clone)) {
    let offer = calls().ringing.remove(&m.call_id);
    let who = offer.as_ref().map_or(m.from.clone(), |o| caller(&o.action, &o.from));
    let video = offer.is_some_and(|o| matches!(o.action, CallAction::Offer { is_video: true, .. }));
    learn_lid(client, &who, emit).await;
    emit(Net::Call(CallNet::Missed { id: m.call_id.clone(), from: jid_str(&who), video }));
}

pub(super) fn on_elsewhere(e: &CallEndedElsewhere, emit: &impl Fn(Net)) {
    calls().ringing.remove(&e.call_id);
    let answered = matches!(e.outcome, whatsapp_rust::wacore::types::call::ElsewhereOutcome::Accepted);
    emit(Net::Call(CallNet::Elsewhere { id: e.call_id.clone(), answered }));
}

#[cfg(test)]
mod tests {
    /// The relay's DTLS certificate. rcgen's default key is P-384 now, which rtc-dtls refuses
    /// ("Unsupported key_pair", so no call connected); build.ps1 patches calls to ask for P-256.
    #[test]
    fn relay_certificate_can_be_made() {
        let Ok(provider) = rtc_dtls::crypto_provider::default_provider() else { panic!("no DTLS crypto provider") };
        let names = || vec!["wa-voip".to_owned()];
        let p256 = rtc_dtls::crypto::Certificate::generate_self_signed_with_alg(names(), &rcgen::PKCS_ECDSA_P256_SHA256, provider.crypto());
        assert!(p256.is_ok());
        let default = rtc_dtls::crypto::Certificate::generate_self_signed(names(), provider.crypto());
        assert!(default.is_err(), "rcgen's default key works with rtc-dtls again: the build.ps1 patch can go");
    }
}
