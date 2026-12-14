use crate::bridgehandler::check_assetto_bridge;
use crate::udp;
use crate::SharedAppState;
use crate::AppWindow;
use std::sync::mpsc::Receiver;

pub fn update_loop(state: SharedAppState, ui_weak: slint::Weak<AppWindow>,stop_rx: Receiver<()>) {
    check_assetto_bridge().ok();

    let mut bridge = match udp::UdpBridge::new(58420) {
        Ok(bridge) => bridge,
        Err(error) => {
            eprintln!("Failed to create UDP bridge: {error}");
            match udp::UdpBridge::new(58421) {
                Ok(bridge) => bridge,
                Err(error) => {
                    eprintln!("Failed to create backup UDP bridge: {error}");
                    return;
                }
            }
        }
    };

    println!("Assetto Corsa Bridge established!");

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

            let mut state = state.write().unwrap();
            state.latest_position = Some(position);
            state.connected = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = ui_weak.upgrade_in_event_loop(move |ui| {
        ui.set_position_text("NO POSITION DETECTED".to_string().into());
    });
}
