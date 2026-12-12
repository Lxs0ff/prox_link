use std::sync::Arc;
use tokio::sync::mpsc;
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
    RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceServer,
    RTCPeerConnectionIceEvent, RTCSessionDescription
};

use webrtc::runtime::TokioRuntime;

struct Handler {
    local_ice_tx: mpsc::UnboundedSender<RTCIceCandidateInit>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(candidate) = event.candidate.to_json() {
            let _ = self.local_ice_tx.send(candidate);
        }
    }
}

pub struct RtcManager {
    pc: Arc<dyn PeerConnection>
}

impl RtcManager {
    async fn new() -> Result<(Self, RTCSessionDescription, mpsc::UnboundedReceiver<RTCIceCandidateInit>),Box<dyn std::error::Error>,> {
        let (local_ice_tx, local_ice_rx) = mpsc::unbounded_channel();

        let config = RTCConfigurationBuilder::default()
            .with_ice_servers(vec![RTCIceServer {
                urls: vec!["stun:stun.l.google.com:19302".to_owned()],
                ..Default::default()
            }])
            .build();

        let pc = PeerConnectionBuilder::new()
            .with_configuration(config)
            .with_runtime(Arc::new(TokioRuntime))
            .with_handler(Arc::new(Handler { local_ice_tx }))
            .with_udp_addrs(vec!["0.0.0.0:0"])
            .build()
            .await?;

        let offer = pc.create_offer(None).await?;
        pc.set_local_description(offer.clone()).await?;

        let pc: Arc<dyn PeerConnection> = Arc::new(pc);

        Ok((Self { pc }, offer, local_ice_rx))
    }

    async fn add_remote_ice(&self,candidate: RTCIceCandidateInit) -> Result<(), webrtc::error::Error> {
        self.pc.add_ice_candidate(candidate).await
    }

    async fn close(self) -> Result<(), webrtc::error::Error> {
        self.pc.close().await
    }
}