mod bridgehandler;
mod networking;
mod telemetry;
mod audio;

use bridgehandler::check_assetto_bridge;
use networking::udp;

use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;
use tokio::sync::mpsc;

use crate::bridgehandler::check_beamng_bridge;

slint::include_modules!();

enum UiCommand {
    CreateRoom { username: String },
    JoinRoom { username: String, code: String },
    GenerateNewInvite,
    LeaveRoom,
}

//#[tokio::main]
fn main()  {
    //let ui = AppWindow::new().expect("App window creation error!");
    //ui.run()
    check_assetto_bridge().ok();
    check_beamng_bridge().ok();
    let bridge = udp::UdpBridge::new(58420);
    println!("Bridge Estalished!");
    match bridge {
        Err(_) => return,
        Ok(mut bridge) => {
            loop {
                bridge.read();
                if let Some(info) = &bridge.last_pos {
                    println!("{:#?}",info.)
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}
