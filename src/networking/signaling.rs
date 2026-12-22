use std::{sync::Arc, time::Instant};
use bytes::BytesMut;
use slint::Model;
use tokio::sync::Notify;
use async_trait::async_trait;
use webrtc::{data_channel::RTCDataChannelInit, media_stream::MediaStreamTrack};
use std::time::Duration;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent}, media_stream::track_local::static_sample::TrackLocalStaticSample, peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, 
        RTCConfigurationBuilder, RTCIceGatheringState, RTCIceServer, 
        RTCPeerConnectionIceEvent, RTCSessionDescription
    }
};
use crate::{SharedAppState, audio};

type Ws = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

use tokio_tungstenite::{connect_async,tungstenite::Message,};
use futures_util::{SinkExt, StreamExt};

pub enum RtcErrors {
    SignalingFail
}

#[derive(Clone)]
struct IceHandler {
    app_state: SharedAppState,    
    gathering_complete: Arc<Notify>,
    peer: String,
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
        let label = dc.label().await.unwrap_or_default();
        match label.as_str() {
            "data" => {
                self.app_state.write().unwrap().dcs.insert(self.peer.clone(), dc.clone());
                tokio::spawn(handle_channel(dc, self.app_state.clone(), false, self.peer.clone()));
            }
            "voice" => {
                self.app_state.write().unwrap().vdcs.insert(self.peer.clone(), dc.clone());
                tokio::spawn(audio::handle_voice_channel(dc, self.app_state.clone(), false, self.peer.clone()));
            }
            other => eprintln!("unknown data channel: {other}"),
        }
        /* 
        self.app_state
            .write()
            .unwrap()
            .dcs
            .insert(self.peer.clone(), Arc::clone(&dc));
        tokio::spawn(handle_channel(dc, Arc::clone(&self.app_state),false,self.peer.clone()));
        */
    }

}

fn remove_player(state: &SharedAppState, user: &str) -> bool {
    let mut found = false;
    {
        let mut state = state.write().unwrap();
        if let Some(i) = state.plr_list.iter().position(|p| p.username == user) {
            state.plr_list.remove(i);
            found = true;
        }
    }

    let ui_weak = state.read().unwrap().ui.clone();
    let user = user.to_string();
    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
        let players = ui.get_players();
        for i in 0..players.row_count() {
            if let Some(p) = players.row_data(i) {
                if p.name.as_str() == user {
                    let _ = players.remove_row(i);
                    break;
                }
            }
        }
    });

    found
}

async fn broadcast(state: &SharedAppState, except: &str, msg: &str) {
    let dcs: Vec<_> = state.read().unwrap().dcs.iter()
        .filter(|(username, _)| username.as_str() != except)
        .map(|(_, dc)| Arc::clone(dc))
        .collect();

    for dc in dcs {
        let _ = dc.send_text(msg).await;
    }
}

pub async fn broadcast_bytes(state: &SharedAppState, except: &str, msg: BytesMut) {
    let dcs: Vec<_> = state.read().unwrap().dcs.iter()
        .filter(|(username, _)| username.as_str() != except)
        .map(|(_, dc)| Arc::clone(dc))
        .collect();

    for dc in dcs {
        let _ = dc.send(msg.clone()).await;
    }
}

pub async fn peer_gone(state: &SharedAppState, user: &str) {
    let was_known = remove_player(state, user);
    {
        let mut state = state.write().unwrap();
        state.dcs.remove(user);
        state.pcs.remove(user);
    }

    if was_known {
        broadcast(state, user, &format!("/leaving {user}")).await;
    }
}

const HEADING_SIGN: f32 = 1.0;
const HEADING_OFFSET: f32 = 0.0;

fn relative_to(me: &crate::telemetry::PlayerPosition, them: &crate::telemetry::PlayerPosition) -> (f32, f32, f32) {
    let (mx, my, mu, tx, ty, tu) = (me.x, me.z, me.y, them.x, them.z, them.y);
    let (dx, dy, du) = (tx - mx, ty - my, tu - mu);
    let dist = (dx * dx + dy * dy + du * du).sqrt();
    let flat = (dx * dx + dy * dy).sqrt();

    let (sh, ch) = (HEADING_SIGN * me.yaw + HEADING_OFFSET).sin_cos();
    let front = dx * sh + dy * ch;
    let right = dx * ch - dy * sh;

    (dist, right.atan2(front), du.atan2(flat))
}

async fn handle_channel(dc: Arc<dyn DataChannel>, state: SharedAppState, owner:bool, peer_username: String) {
    while let Some(event) = dc.poll().await {
        match event {
            DataChannelEvent::OnOpen => {
                let msg = format!("/newplr {}",state.read().unwrap().username);
                if let Err(err) = dc.send_text(msg.as_str()).await {
                    eprintln!("send failed: {err}");
                }
            }
            DataChannelEvent::OnMessage(msg) => {
                if msg.is_string {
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
                            if !state.read().unwrap().plr_seen.contains(&user) {
                                state.write().unwrap().plr_seen.insert(user.clone());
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
                                    distance: 0.0,
                                    yaw:0.0,
                                    pitch:0.0,
                                    roomhash: None
                                });
                            }
                        }
                    } 
                    else if msg_string.starts_with("/leaving"){
                        let user = msg_string.strip_prefix("/leaving ").unwrap().to_owned();
                        if owner {
                            peer_gone(&state, &user).await;
                        } else {
                            remove_player(&state, &user);
                            if user == peer_username { break; }
                        }
                        state.write().unwrap().plr_seen.remove(&user);
                    }
                    println!("Received: {}", msg_string);
                } else {
                    let pos: crate::telemetry::PlayerPosition = match serde_json::from_slice(&msg.data) {
                        Ok(pos) => pos,
                        Err(err) => {
                            eprintln!("Failed to deserialize position: {err}");
                            return;
                        }
                    };
                    {
                        let voice = state.read().unwrap().voice.clone();
                        if let Some(voice) = voice {
                            let mut dstate = state.write().unwrap();
                            if let Some(self_pos) = dstate.latest_position.as_ref() {
                                let (dst, yaw, pitch) = relative_to(&self_pos, &pos);
                                for p in dstate.plr_list.iter_mut() {
                                    if p.username == pos.username {
                                        p.distance = dst;
                                        p.yaw = yaw;
                                        p.pitch = pitch;
                                        p.roomhash = Some(pos.room_hash);
                                        voice.lock().unwrap().set_position(&p.username, p.yaw, p.pitch, p.distance);
                                    }
                                }
                            }
                        }
                    }
                    if owner {
                        broadcast_bytes(&state, &pos.username, msg.data).await;
                    }
                }
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
    if owner {
        peer_gone(&state, &peer_username).await;
    } else {
        let still_connected = state.read().unwrap().pcs.contains_key(&peer_username);
        if still_connected {
            let _ = slint::invoke_from_event_loop(move || {
                let ui_weak = state.read().unwrap().ui.clone();
                let _ = ui_weak.upgrade_in_event_loop(|ui| {
                    ui.invoke_leave_room_clicked();
                });
            });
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
        .with_handler(Arc::new(IceHandler { app_state, gathering_complete:gflag_clone, peer:peer_username.clone()}))
        .with_udp_addrs(vec!["0.0.0.0:0"])
        .build()
        .await?;
    
    let pc: Arc<dyn PeerConnection> = Arc::new(pc);
    
    state.write().unwrap().pcs.insert(peer_username.clone(), Arc::clone(&pc));

    if owner {

        let channel = pc.create_data_channel("data", None).await?;
        let voice = pc.create_data_channel("voice", Some( RTCDataChannelInit {ordered: false,max_retransmits: Some(0),..Default::default()})).await?;

        state.write().unwrap().dcs.insert(peer_username.clone(), Arc::clone(&channel));
        state.write().unwrap().vdcs.insert(peer_username.clone(), Arc::clone(&voice));
        
        tokio::spawn(handle_channel(channel, Arc::clone(&state),true,peer_username.clone()));
        tokio::spawn(audio::handle_voice_channel(voice,Arc::clone(&state),true,peer_username.clone()));

        let offer = pc.create_offer(None).await?;
        pc.set_local_description(offer).await?;

        let _ = tokio::time::timeout(Duration::from_secs(10), gathering_flag.notified()).await;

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

        let _ = tokio::time::timeout(Duration::from_secs(10), gathering_flag.notified()).await;
        
        let sdp = pc.local_description().await.ok_or("local description not set")?;
        Ok(serde_json::to_string(&sdp)?)
    } else { 
        Ok(String::new())
    }
}

async fn next_text(ws: &mut Ws, secs: Option<u64>) -> Result<String, RtcErrors> {
    let read = async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Message::Close(_))) => return Err(RtcErrors::SignalingFail),
                Some(Ok(_)) => continue,   // ping/pong/binary, skip
                _ => return Err(RtcErrors::SignalingFail),
            }
        }
    };

    match secs {
        Some(s) => match tokio::time::timeout(Duration::from_secs(s), read).await {
            Ok(result) => result,
            Err(_) => {
                println!("next_text timed out after {s}s");
                Err(RtcErrors::SignalingFail)
            }
        },
        None => read.await,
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

    let first = next_text(&mut ws, Some(10)).await?;

    println!("Connection message: {first}");

    println!("Connected...");

    let mut candidates_str;

    if token.is_some() {

        println!("Waiting for peer to join ...");

        let mut message = next_text(&mut ws, None).await?;

        println!("Peer join message recved -> {}", message);

        ws.send(Message::text(self_username))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;
        
        println!("Waiting for peer username...");

        message = next_text(&mut ws, Some(10)).await?;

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

        message = next_text(&mut ws, Some(15)).await?;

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

        let mut message = next_text(&mut ws, Some(10)).await?;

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

        message = next_text(&mut ws, Some(15)).await?;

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