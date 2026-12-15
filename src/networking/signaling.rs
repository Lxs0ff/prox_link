use std::sync::Arc;
use slint::Model;
use tokio::sync::Notify;
use async_trait::async_trait;
use std::time::Duration;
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
        let host_username = {
            let state = self.app_state.read().unwrap();
            state.pcs.keys().next().cloned()
        };

        if let Some(host_username) = host_username {
            self.app_state
                .write()
                .unwrap()
                .dcs
                .insert(host_username, Arc::clone(&dc));
        }
        tokio::spawn(handle_channel(dc, Arc::clone(&self.app_state),false));
    }
}

async fn handle_channel(dc: Arc<dyn DataChannel>, state: SharedAppState, owner:bool) {
    while let Some(event) = dc.poll().await {
        match event {
            DataChannelEvent::OnOpen => {
                let msg = format!("/newplr {}",state.read().unwrap().username);
                if let Err(err) = dc.send_text(msg.as_str()).await {
                    eprintln!("send failed: {err}");
                }
            }
            DataChannelEvent::OnMessage(msg) => {
                let msg_string = String::from_utf8_lossy(&msg.data).into_owned();
                if msg_string.starts_with("/newplr") {
                    let user = msg_string.strip_prefix("/newplr ").unwrap().to_owned();
                    if owner {
                        let dcs_users: Vec<String> = {
                            let state = state.read().unwrap();
                            state.dcs.keys().cloned().collect()
                        };
                        for username in &dcs_users {
                            println!("checking {username:?}");
                            if username.as_str() != user {
                                let peer_dc = {
                                    let app = state.read().unwrap();
                                    app.dcs.get(username).cloned()
                                };
                                if let Some(peer_dc) = peer_dc {
                                    let message = format!("/newplr {user}");
                                    if let Err(err) = peer_dc.send_text(&message).await {
                                        eprintln!("send failed: {err}");
                                    }
                                    
                                    println!(
                                        "Forwarding new player {user} to {username}; connected peers: {:?}",
                                        dcs_users
                                    );
                                    
                                }
                            }  else {
                                println!("boardcasting users to {username}");
                                for usr in &dcs_users {
                                    if usr != username {
                                        let peer_dc = {
                                            let app = state.read().unwrap();
                                            app.dcs.get(username).cloned()
                                        };
                                        if let Some(peer_dc) = peer_dc {
                                            let message = format!("/newplr {usr}");
                                            if let Err(err) = peer_dc.send_text(&message).await {
                                                eprintln!("send failed: {err}");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        let state_for_ui = Arc::clone(&state);
                        let user_ui = user.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = state_for_ui.read().unwrap().ui.upgrade() {
                                let players = ui.get_players();
                                let _ = players.push_row(crate::playerInfo {
                                    name: user_ui.into(),
                                    is_speaking: false,
                                    distance_meters: 0,
                                });
                            }
                        });
                        let mut app = state.write().unwrap();
                        let idx = app.plr_list.len();
                        app.plr_list.push(crate::Player {
                            username: user.into(),
                            listidx: idx,
                        });
                    }
                }
                println!("Received: {}", msg_string);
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
    
    state.write().unwrap().pcs.insert(peer_username.clone(), Arc::clone(&pc));

    if owner {

        let channel = pc.create_data_channel("data", None).await?;

        state.write().unwrap().dcs.insert(peer_username, Arc::clone(&channel));
        
        tokio::spawn(handle_channel(channel, Arc::clone(&state),true));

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

    let first = ws
    .next()
    .await
    .ok_or(RtcErrors::SignalingFail)?
    .map_err(|e| {
        eprintln!("first websocket frame error: {e}");
        RtcErrors::SignalingFail
    })?;

    println!("Connection message: {first}");

    println!("Connected...");

    let mut candidates_str;

    if token.is_some() {

        println!("Waiting for peer to join ...");

        let mut message = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| RtcErrors::SignalingFail)?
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

        message = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| RtcErrors::SignalingFail)?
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

        let mut message = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| RtcErrors::SignalingFail)?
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

        message = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| RtcErrors::SignalingFail)?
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
                eprintln!("Guest websocket send failed: {err}");
                RtcErrors::SignalingFail
            })?;

        println!("Sent RTCIceCandidates!");
        
        println!("Remote candidates successfully added for {}",username);
        Ok(username.to_string())
    }
}