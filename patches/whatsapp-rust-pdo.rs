
// ---- whatsapp-rs patch (appended to src/pdo.rs by build.ps1) ----
// whatsapp-rust 0.8 has no way to ask the phone to upload a sticker again. Favorite
// stickers synced from the phone often carry an expired (or no) download link, and
// WhatsApp Web gets them back with this request: the phone answers with a
// PeerDataOperationRequestResponseMessage holding a fresh StickerMessage per sticker.
impl Client {
    /// Asks the primary phone to re-upload stickers, by their file SHA-256 (base64).
    /// The answer arrives later as a peer protocol message from our own phone.
    pub async fn request_sticker_reupload(self: &Arc<Self>, file_sha256_b64: &[String]) -> Result<String, PdoError> {
        let device_snapshot = self.persistence_manager.get_device_snapshot();
        let peer_target = self_peer_target(&device_snapshot)?;
        let mut req = wa::message::PeerDataOperationRequestMessage::default();
        req.peer_data_operation_request_type = Some(wa::message::PeerDataOperationRequestType::UPLOAD_STICKER);
        for h in file_sha256_b64 {
            let mut r = wa::message::peer_data_operation_request_message::RequestStickerReupload::default();
            r.file_sha256 = Some(h.clone());
            req.request_sticker_reupload.push(r);
        }
        let mut protocol_message = wa::message::ProtocolMessage::default();
        protocol_message.r#type = Some(wa::message::protocol_message::Type::PEER_DATA_OPERATION_REQUEST_MESSAGE);
        protocol_message.peer_data_operation_request_message = waproto::protobuf::MessageField::some(req);
        let mut msg = wa::Message::default();
        msg.protocol_message = waproto::protobuf::MessageField::some(protocol_message);
        let request_id = self.generate_message_id();
        self.ensure_e2e_sessions(std::slice::from_ref(&peer_target)).await?;
        self.send_peer_message_with_id(peer_target, &msg, request_id.as_str()).await?;
        Ok(request_id.into_string())
    }
}

// whatsapp-rust 0.8 can only speak standard Opus in a call with libopus, a C library that
// needs CMake to build. whatsapp-rs has a pure-Rust Opus codec; this hands one to each call.
// `make(true)` is the call's own codec (encodes too), `make(false)` a decoder for one group
// participant.
#[cfg(feature = "voip-engine-wacore")]
pub type AppOpus = fn(bool) -> Option<Box<dyn wacore::voip::ForeignAudioCodec>>;
#[cfg(feature = "voip-engine-wacore")]
pub static APP_OPUS: std::sync::OnceLock<AppOpus> = std::sync::OnceLock::new();
#[cfg(feature = "voip-engine-wacore")]
struct AppOpusFactory(AppOpus);
#[cfg(feature = "voip-engine-wacore")]
impl wacore::voip::ForeignAudioCodecFactory for AppOpusFactory {
    fn create(&self) -> Option<Box<dyn wacore::voip::ForeignAudioCodec>> {
        (self.0)(false)
    }
}
#[cfg(feature = "voip-engine-wacore")]
pub(crate) fn with_app_opus(engine: wacore::voip::CallEngine) -> wacore::voip::CallEngine {
    let Some(make) = APP_OPUS.get().copied() else { return engine };
    let engine = engine.with_foreign_audio_codec_factory(Box::new(AppOpusFactory(make)));
    match make(true) {
        Some(c) => engine.with_foreign_audio_codec(c),
        None => engine,
    }
}
