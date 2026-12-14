use std::sync::Arc;
use tokio::sync::Notify;
use async_trait::async_trait;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent}, peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, 
        RTCConfigurationBuilder, RTCIceGatheringState, RTCIceServer, 
        RTCPeerConnectionIceEvent, RTCSessionDescription
    }
};

use crate::SharedAppState;

use tokio_tungstenite::{connect_async,tungstenite::Message,};
use futures_util::{SinkExt, StreamExt};

pub enum RtcErrors {
    SignalingFail
}

#[derive(Clone)]
struct IceHandler {
    app_state: SharedAppState,    
    gathering_complete: Arc<Notify>,
}

#[async_trait]
impl PeerConnectionEventHandler for IceHandler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Some(candidates) = self.app_state.write().unwrap().ice_candidates.as_mut() {
            candidates.push(event.candidate.to_string());
        }
    }

    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.gathering_complete.notify_one();
        }
    }

    async fn on_data_channel(&self, dc: Arc<dyn DataChannel>) {
        tokio::spawn(handle_channel(dc, Arc::clone(&self.app_state)));
    }
}

async fn handle_channel(dc: Arc<dyn DataChannel>, state: SharedAppState) {
    println!("handle_channel spawned");
    while let Some(event) = dc.poll().await {
        match event {
            DataChannelEvent::OnOpen => {
                if let Err(err) = dc.send_text("Channel open").await {
                    eprintln!("send failed: {err}");
                }
            }
            DataChannelEvent::OnMessage(msg) => {
                println!("Received: {}", String::from_utf8_lossy(&msg.data));
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
}

async fn fetch_creds(username: String) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let response = reqwest::Client::new()
        .get(format!("https://0x1.lxsdev.net/turn-cred?username={}",username))
        .send()
        .await?;

    let status = response.status();
    let body = response.text().await?;

    if !status.is_success() {
        return Err(format!("Credential request failed ({status}): {body}").into());
    }

    let creds = serde_json::from_str(&body)
        .map_err(|e| format!("Credential endpoint returned invalid JSON: {e}; body: {body}"))?;

    Ok(creds)
}

async fn make_peer_connection(app_state: SharedAppState,peer_username: String, owner:bool) -> Result<String, Box<dyn std::error::Error>> {

    let self_username = {
        let state = app_state.read().unwrap();
        state.username.clone()
    };

    let creds = fetch_creds(self_username).await?;

    let config = RTCConfigurationBuilder::default()
        .with_ice_servers(vec![
            RTCIceServer {
                urls: vec!["stun:stun.cloudflare.com:3478".to_owned()],
                ..Default::default()
            },
            RTCIceServer {
                urls: vec!["turn:turn.lxsdev.net:3478".to_owned()],
                username: creds["username"].as_str().unwrap_or_default().to_owned(),
                credential: creds["password"].as_str().unwrap_or_default().to_owned(),
                ..Default::default()
            },
        ])
        .build();

    let state = app_state.clone();
    let gathering_flag = Arc::new(Notify::new());
    state.write().unwrap().temp_gathering_flag = Arc::clone(&gathering_flag);
    let gflag_clone = Arc::clone(&gathering_flag);

    let pc = PeerConnectionBuilder::new()
        .with_configuration(config)
        .with_handler(Arc::new(IceHandler { app_state, gathering_complete:gflag_clone}))
        .with_udp_addrs(vec!["0.0.0.0:0"])
        .build()
        .await?;
    
    let pc: Arc<dyn PeerConnection> = Arc::new(pc);
    
    state.write().unwrap().pcs.insert(peer_username, Arc::clone(&pc));

    if owner {

        let channel = pc.create_data_channel("data", None).await?;
        tokio::spawn(handle_channel(channel, Arc::clone(&state)));

        let offer = pc.create_offer(None).await?;
        pc.set_local_description(offer).await?;

        gathering_flag.notified().await;

        let offer = pc.local_description().await.ok_or("local description not set")?;
        Ok(serde_json::to_string(&offer)?)
    } else {
        Ok(String::new())
    }
}

async fn complete_peer_connection(app_state: SharedAppState, sdp_string: String,username: String, owner:bool) -> Result<String, Box<dyn std::error::Error>> {
    let remote: RTCSessionDescription = serde_json::from_str(&sdp_string)?;

    let pc = {
        let state = app_state.read().unwrap();
        state.pcs[&username].clone()
    };

    pc.set_remote_description(remote).await?;

    if !owner {
        let answer = pc.create_answer(None).await?;
        pc.set_local_description(answer).await?;

        let gathering_flag = {
            let state = app_state.read().unwrap();
            Arc::clone(&state.temp_gathering_flag)
        };

        gathering_flag.notified().await;
        
        let sdp = pc.local_description().await.ok_or("local description not set")?;
        Ok(serde_json::to_string(&sdp)?)
    } else { 
        Ok(String::new())
    }
}

pub async fn signal(room_code: String, token: Option<String>, state: SharedAppState) -> Result<String, RtcErrors> {

    let self_username = {
        let state = state.read().unwrap();
        state.username.clone()
    };

    let mut url = format!("wss://0x1.lxsdev.net/ws?id={}", room_code.trim());

    if token.is_some() {
        url = format!("{url}&token={}",token.clone().unwrap());
    }

    println!("Connecting to ws -> {}", url);

    let (mut ws, _response) = connect_async(url)
        .await
        .map_err(|err| {
            println!("Couldn't connect the ws: {}",err);
            RtcErrors::SignalingFail
        })?;

    println!("Waiting for connection message...");

    ws
        .next()
        .await
        .ok_or(RtcErrors::SignalingFail)?
        .map_err(|_| RtcErrors::SignalingFail)?;

    println!("Connected...");

    let mut candidates_str;

    if token.is_some() {

        println!("Waiting for peer to join ...");

        let mut message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        println!("Peer join message recved -> {}", message);

        ws.send(Message::text(self_username))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;
        
        println!("Waiting for peer username...");

        message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        let mut body = message.to_string();

        let mut value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            eprintln!("Peer returned invalid JSON: {e}; body: {body}");
            RtcErrors::SignalingFail
        })?;

        let username = value["data"].as_str().unwrap_or_default();

        println!("Peer username -> {}", username);

        let rtcIceCandidates = match make_peer_connection(Arc::clone(&state), username.to_string(), true).await {
            Ok(value) => value,
            Err(err) => {
                eprintln!("Failed to make peer connection: {err:?}");
                return Err(RtcErrors::SignalingFail);
            }
        };

        ws.send(Message::text(rtcIceCandidates))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;

        println!("Waiting for peer RTCIceCandidates ...");

        message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        body = message.to_string();

        let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            eprintln!("Peer returned invalid JSON: {e}; body: {body}");
            RtcErrors::SignalingFail
        })?;

        candidates_str = value["data"].as_str().unwrap_or_default().clone();

        //println!("RTCIceCandidates recved -> {}", candidates_str);

        complete_peer_connection(state, candidates_str.to_string(), username.to_string(),true)
            .await
            .map_err(|_| RtcErrors::SignalingFail)?;
        
        println!("Remote candidates successfully added for {}",username);
        Ok(username.to_string())
    } else {

        println!("Waiting for owner username ...");

        let mut message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        let mut body = message.to_string();

        let mut value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            eprintln!("Peer returned invalid JSON: {e}; body: {body}");
            RtcErrors::SignalingFail
        })?;

        let username = value["data"].as_str().unwrap_or_default();

        println!("Owner username -> {}", username);

        ws.send(Message::text(self_username))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;

        let _ = match make_peer_connection(Arc::clone(&state), username.to_string(),false).await {
            Ok(value) => value,
            Err(err) => {
                eprintln!("Failed to make peer connection: {err:?}");
                return Err(RtcErrors::SignalingFail);
            }
        };
        
        println!("Waiting for owner RTCIceCandidates ...");

        message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        body = message.to_string();

        let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            eprintln!("Peer returned invalid JSON: {e}; body: {body}");
            RtcErrors::SignalingFail
        })?;

        candidates_str = value["data"].as_str().unwrap_or_default().clone();

        //println!("RTCIceCandidates recved -> {}", candidates_str);

        let rtcIceCandidates = complete_peer_connection(state, candidates_str.to_string(), username.to_string(),false)
            .await
            .map_err(|_| RtcErrors::SignalingFail)?;

        ws.send(Message::text(rtcIceCandidates))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;

        println!("Sent RTCIceCandidates!");
        
        println!("Remote candidates successfully added for {}",username);
        Ok(username.to_string())
    }
}