use crate::bridgehandler::check_beamng_bridge;
use crate::udp;
use crate::SharedAppState;
use crate::AppWindow;
use std::sync::mpsc::Receiver;

pub fn update_loop(state: SharedAppState, ui_weak: slint::Weak<AppWindow>,stop_rx: Receiver<()>) {
    check_beamng_bridge().ok();

    let mut bridge = match udp::UdpBridge::new(58420,state.read().unwrap().username.clone()) {
        Ok(bridge) => bridge,
        Err(error) => {
            eprintln!("Failed to create UDP bridge: {error}");
            return;
        }
    };

    println!("BeamNG Bridge established!");

    let handle = tokio::runtime::Handle::current();

    loop {
        
        if stop_rx.try_recv().is_ok() {
            break;
        }
        if let Some(position) = bridge.read() {
            /* 
            let text = format!(
                "X: {:.2}\nY: {:.2}\nZ: {:.2}\nYaw: {:.2}\nPitch: {:.2}\nRoom: {}",
                position.x,
                position.y,
                position.z,
                position.yaw,
                position.pitch,
                position.room_string
            );
            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_position_text(text.into());
            });
            */

            {
                let mut state = state.write().unwrap();
                state.latest_position = Some(position.clone());
            }

             let encoded = match serde_json::to_vec(&position) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("Failed to serialize position: {err}");
                    return;
                }
            };

            let payload = bytes::BytesMut::from(encoded.as_slice());

            let dcs: Vec<_> = state.read().unwrap().dcs.values().cloned().collect();

            handle.spawn(async move {
                for dc in dcs {
                    let _ = dc.send(payload.clone()).await;
                }
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    println!("Bridge exited")

}
