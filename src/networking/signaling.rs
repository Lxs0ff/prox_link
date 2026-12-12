
use tokio_tungstenite::{connect_async,tungstenite::Message,};
use futures_util::{SinkExt, StreamExt};

pub enum RtcErrors {
    SignalingFail
}

pub async fn signal(room_code: String) -> Result<(), RtcErrors> {
    let url = format!("wss://0x1.lxsdev.net/ws?id={}", room_code.trim());

    println!("Connecting to ws -> {}", url);

    let (mut ws, _response) = connect_async(url)
        .await
        .map_err(|err| {
            println!("Couldn't connect the ws: {}",err);
            RtcErrors::SignalingFail
        })?;

    println!("Connected...");

    ws.send(Message::text("Test"))
        .await
        .map_err(|err| {
            println!("Couldn't send the message: {}",err);
            RtcErrors::SignalingFail
        })?;

    println!("Waiting for message...");

    let message = ws
        .next()
        .await
        .ok_or(RtcErrors::SignalingFail)?
        .map_err(|_| RtcErrors::SignalingFail)?;

    println!("Message recved -> {}", message);

    let Message::Text(text) = message else {
        return Err(RtcErrors::SignalingFail);
    };

    Ok(())
}