
use tokio_tungstenite::{connect_async,tungstenite::Message,};
use futures_util::{SinkExt, StreamExt};

pub enum RtcErrors {
    SignalingFail
}

pub async fn signal(room_code: String, token: Option<String>) -> Result<(), RtcErrors> {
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

    if token.is_some() {

        println!("Waiting for peer to join ...");

        let mut message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        println!("Peer join message recved -> {}", message);

        ws.send(Message::text("TEST:OWNER ICE CANDIDATES"))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;
        
        println!("Sent RTCIceCandidates!");

        println!("Waiting for peer RTCIceCandidates ...");

        message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        println!("RTCIceCandidates recved -> {}", message);
        
    } else {
        
        println!("Waiting for owner RTCIceCandidates ...");

        let mut message = ws
            .next()
            .await
            .ok_or(RtcErrors::SignalingFail)?
            .map_err(|_| RtcErrors::SignalingFail)?;

        println!("RTCIceCandidates recved -> {}", message);

        ws.send(Message::text("TEST:PEER ICE CANDIDATES"))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;

        println!("Sent RTCIceCandidates!")

    }

    Ok(())
}