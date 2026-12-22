use std::{collections::HashMap, sync::{Arc, Mutex, atomic::{AtomicU32, Ordering::Relaxed}}, time::Duration};

use bytes::BytesMut;
use cpal::{Host, traits::{DeviceTrait, HostTrait, StreamTrait}};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::{Consumer, Observer, Producer, Split}};
use webrtc::data_channel::{DataChannel, DataChannelEvent};

use crate::{SharedAppState, networking::signaling};
use std::error::Error;

use std::sync::{mpsc};

use hrtf::{HrirSphere, HrtfContext, HrtfProcessor, Vec3};

const HRTF_STEPS: usize = 8;
const HRTF_BLOCK: usize = 120;
const RATE: u32 = 48_000;

struct Speaker {
    dec: opus::Decoder,
    prod: HeapProd<f32>,
    volume: Arc<AtomicU32>,
    target_dir: [f32; 3],
    target_gain: f32,
    prev_dir: [f32; 3],
    prev_gain: f32,
    history: Vec<f32>,
}

struct Incoming {
    cons: HeapCons<f32>,
    volume: Arc<AtomicU32>,
    primed: bool,
    prev: [f32; 2],
    next: [f32; 2],
    frac: f64,
}

pub struct Voice {
    stop: mpsc::Sender<()>,
    new_tx: mpsc::Sender<Incoming>,
    speakers: Mutex<HashMap<String, Speaker>>,
    hrtf: Mutex<HrtfProcessor>,
    pub max_dst: f32,
}

fn pick_cfg(ranges: impl Iterator<Item = cpal::SupportedStreamConfigRange>,default: cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    ranges
        .filter(|r| r.sample_format() == cpal::SampleFormat::F32
            && r.min_sample_rate() <= RATE && r.max_sample_rate() >= RATE)
        .min_by_key(|r| r.channels())
        .map(|r| r.with_sample_rate(RATE).config())
        .unwrap_or_else(|| default.config())
}

fn add_unique(parts: &mut Vec<String>, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|s| !s.is_empty()) {
        if !parts.iter().any(|existing| existing == value) {
            parts.push(value.to_owned());
        }
    }
}

pub fn audio_device_choices() -> Result<Vec<(String, cpal::DeviceId,(bool,bool))>, Box<dyn Error>> {
    let host = cpal::default_host();
    let mut choices = Vec::new();

    for device in host.devices()? {
        let description = device.description()?;
        let id = device.id()?;

        let mut details = Vec::new();

        add_unique(&mut details, description.driver());
        add_unique(&mut details, description.manufacturer());
        add_unique(&mut details, description.address());

        for line in description.extended() {
            add_unique(&mut details, Some(line));
        }

        let direction = match (
            description.supports_input(),
            description.supports_output(),
        ) {
            (true, true) => "Input/Output",
            (true, false) => "Input",
            (false, true) => "Output",
            (false, false) => "Audio",
        };

        let label = if details.is_empty() {
            format!("{direction} — {}", description.name())
        } else {
            format!(
                "{direction} — {}",
                details.join(" · ")
            )
        };

        choices.push((label, id, (description.supports_input(),description.supports_output())));
    }

    Ok(choices)
}

impl Voice {

    fn make(max_dst: f32) -> (Voice, mpsc::Receiver<()>, mpsc::Receiver<Incoming>) {
        let (stop, stop_rx) = mpsc::channel();
        let (new_tx, new_rx) = mpsc::channel();
        let sphere = HrirSphere::new(&include_bytes!("IRC_1002_C.bin")[..], RATE).unwrap();
        let hrtf = Mutex::new(HrtfProcessor::new(sphere, 960));
        let v = Voice { stop, new_tx, speakers: Mutex::new(HashMap::new()), hrtf, max_dst};
        (v, stop_rx, new_rx)
    }
 
    pub fn play(&self, name: &str, opus: &[u8]) {
        let mut map = self.speakers.lock().unwrap();

        let sp = map.entry(name.to_string()).or_insert_with(|| {
            let (prod, cons) = HeapRb::<f32>::new(RATE as usize * 2).split();   // stereo
            let volume = Arc::new(AtomicU32::new(1.0f32.to_bits()));
            self.new_tx.send(Incoming {
                cons, volume: Arc::clone(&volume),
                primed: false, prev: [0.0; 2], next: [0.0; 2], frac: 1.0,
            }).ok();
            Speaker {
                dec: opus::Decoder::new(48000, opus::Channels::Mono).unwrap(),
                prod, volume,
                target_dir: [0.0, 0.0, 1.0], target_gain: 1.0,
                prev_dir: [0.0, 0.0, 1.0], prev_gain: 1.0,
                history: vec![],
            }
        });

        let mut pcm = [0f32; 960];
        let Ok(n) = sp.dec.decode_float(opus, &mut pcm, false) else { return };
        if n != 960 || sp.prod.vacant_len() < 1920 { return; }

        // position updates only arrive a few times a second, so ease toward the target
        let mut d = [0.0f32; 3];
        for i in 0..3 { d[i] = sp.prev_dir[i] + (sp.target_dir[i] - sp.prev_dir[i]) * 0.25; }
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len < 1e-3 { d = [0.0, 0.0, 1.0]; } else { for x in &mut d { *x /= len; } }

        let mut out = [(0.0f32, 0.0f32); 960];
        self.hrtf.lock().unwrap().process_samples(HrtfContext {
            source: &pcm,
            output: &mut out,
            new_sample_vector: Vec3::new(d[0], d[1], d[2]),
            prev_sample_vector: Vec3::new(sp.prev_dir[0], sp.prev_dir[1], sp.prev_dir[2]),
            new_gain: sp.target_gain,
            prev_gain: sp.prev_gain,
            history: &mut sp.history,
        });
        sp.prev_dir = d;
        sp.prev_gain = sp.target_gain;

        // one push_slice so the callback never sees half a stereo pair
        let mut inter = [0.0f32; 1920];
        for (i, (l, r)) in out.iter().enumerate() { inter[i * 2] = *l; inter[i * 2 + 1] = *r; }
        sp.prod.push_slice(&inter);
    }

    pub fn set_position(&self, name: &str, yaw: f32, pitch: f32, distance: f32) {
        if let Some(sp) = self.speakers.lock().unwrap().get_mut(name) {
            let (sy, cy) = yaw.sin_cos();
            let (sx, cx) = pitch.sin_cos();
            sp.target_dir = [sy * cx, sx, cy * cx];
            sp.target_gain = (1.0 - distance / self.max_dst).clamp(0.0, 1.0).powi(2);
        }
    }
 
    pub fn set_volume(&self, name: &str, volume: f32) {
        if let Some(sp) = self.speakers.lock().unwrap().get(name) {
            sp.volume.store(volume.to_bits(), Relaxed);
        }
    }

    pub fn set_max_dst(&mut self, dst:f32) {
        self.max_dst = dst;
    }
 
    pub fn remove(&self, name: &str) {
        self.speakers.lock().unwrap().remove(name);
    }

}

fn with_name(name: &str, opus: &[u8]) -> BytesMut {
    let mut b = BytesMut::new();
    b.extend_from_slice(&[name.len() as u8]);
    b.extend_from_slice(name.as_bytes());
    b.extend_from_slice(opus);
    b
}
 
fn split_name(d: &[u8]) -> Option<(&str, &[u8])> {
    let n = *d.first()? as usize;
    if d.len() < 1 + n { return None; }
    Some((std::str::from_utf8(&d[1..1 + n]).ok()?, &d[1 + n..]))
}

pub fn start_voice(state: SharedAppState) {
    // create the voice object and stop tx/rx channels for stopping the mic and speaker output

    let (voice, stop_rx, new_rx) = Voice::make(state.read().unwrap().max_dst.clone());

    {
        // call the lock so onOpen can't be run two times, without a shutdown first
        let mut st = state.write().unwrap();
        if st.voice.is_some() { return; }
        st.voice = Some(Arc::new(voice.into()));
    }

    let rt = tokio::runtime::Handle::current();
 
    std::thread::spawn(move || {
        let host = cpal::default_host();
 
        // Create the mic stream and ring for outputing mic audio
        let selected_in = state.read().unwrap().selected_in_id.clone();
        let selected_out = state.read().unwrap().selected_out_id.clone();
        let Some(mic) = selected_in
            .as_ref()
            .and_then(|id| host.device_by_id(id))
            .or_else(|| host.default_input_device()) else {
                eprintln!("no mic");
                state.write().unwrap().voice = None;
                return;
        };

        let mic_cfg = pick_cfg(mic.supported_input_configs().unwrap(), mic.default_input_config().unwrap());
        let mic_step = mic_cfg.sample_rate as f64 / RATE as f64;
        let mic_ch = mic_cfg.channels as usize;
        println!("{}: {} Hz, {} ch", mic.description().unwrap(), mic_cfg.sample_rate, mic_ch);
        println!("Mic name: {}", mic.name().unwrap());
 
        let (mut mic_prod, mut mic_cons) = HeapRb::<f32>::new(48000).split();
        let (mut pos, mut last) = (0.0f64, 0.0f32);
        let _mic_stream = mic.build_input_stream(
            &mic_cfg,
            move |data: &[f32], _| {
                for frame in data.chunks(mic_ch) {
                    let mono = frame.iter().sum::<f32>() / mic_ch as f32;
                    while pos < 1.0 {
                        let _ = mic_prod.try_push(last + (mono - last) * pos as f32);
                        pos += mic_step;
                    }
                    pos -= 1.0;
                    last = mono;
                }
            },
            |e| eprintln!("mic error: {e}"),
            None,
        ).unwrap();
        _mic_stream.play().unwrap();

        // Creating the speaker stream and vector of incoming data, for playing audio
 
        let Some(speaker) = selected_out
            .as_ref()
            .and_then(|id| host.device_by_id(id))
            .or_else(|| host.default_output_device()) else {
            eprintln!("no speakers");
            state.write().unwrap().voice = None;
            return;
        };

        let out_cfg = pick_cfg(speaker.supported_output_configs().unwrap(), speaker.default_output_config().unwrap());
        let out_step = RATE as f64 / out_cfg.sample_rate as f64;
        let out_ch = out_cfg.channels as usize;

        println!("{}: {} Hz, {} ch", speaker.description().unwrap(), out_cfg.sample_rate, out_ch);
        println!("Speaker name: {}", speaker.name().unwrap());
 
        let mut incoming: Vec<Incoming> = Vec::new();

        let _speaker_stream = speaker.build_output_stream(
            &out_cfg,
            move |out: &mut [f32], _| {
                while let Ok(s) = new_rx.try_recv() { incoming.push(s); } // new speakers appear here
                out.fill(0.0);
                for s in incoming.iter_mut() {

                    let buffered = s.cons.occupied_len();
                    if !s.primed {
                        if buffered < 1_920 { continue; }
                        s.primed = true;
                    } else if buffered == 0 {
                        s.primed = false;
                        continue;
                    }

                    let vol = f32::from_bits(s.volume.load(Relaxed));

                    for frame in out.chunks_mut(out_ch) {
                        while s.frac >= 1.0 {
                            s.prev = s.next;
                            s.next = [s.cons.try_pop().unwrap_or(0.0), s.cons.try_pop().unwrap_or(0.0)];
                            s.frac -= 1.0;
                        }
                        let t = s.frac as f32;
                        let l = (s.prev[0] + (s.next[0] - s.prev[0]) * t) * vol;
                        let r = (s.prev[1] + (s.next[1] - s.prev[1]) * t) * vol;
                        s.frac += out_step;

                        if out_ch == 1 { frame[0] += (l + r) * 0.5; }
                        else { frame[0] += l; frame[1] += r; }
                    }
                }
                for x in out.iter_mut() { *x = x.clamp(-1.0, 1.0); }
            },
            |e| eprintln!("speaker error: {e}"),
            None,
        ).unwrap();
        _speaker_stream.play().unwrap();
        
        let mut enc = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut frame = [0f32; 960];
        let mut out = [0u8; 512];
        

        // Loop for sending mic data

        loop {

            if !matches!(stop_rx.try_recv(), Err(mpsc::TryRecvError::Empty)) { break; }
            if mic_cons.occupied_len() < 960 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            mic_cons.pop_slice(&mut frame);

            let Ok(n) = enc.encode_float(&frame, &mut out) else { continue };
 
            let (me, hosting, dcs) = {
                let st = state.read().unwrap();
                (st.username.clone(), st.hosting, st.vdcs.values().cloned().collect::<Vec<_>>())
            };

            let pkt = if hosting { with_name(&me, &out[..n]) } else { BytesMut::from(&out[..n]) };
            let packet_len = pkt.len();

            rt.spawn(async move {
                for dc in dcs { let _ = dc.send(pkt.clone()).await; }
            });
        }
    });
}

pub fn stop_voice(state: SharedAppState) {
    // call the stop tx for the voice object loops
    if let Some(v) = state.write().unwrap().voice.take() {
        let _ = v.lock().unwrap().stop.send(());
    }
}

pub async fn handle_voice_channel(dc: Arc<dyn DataChannel>, state: SharedAppState, owner: bool, peer_username: String) {
    while let Some(event) = dc.poll().await {
        match event {
            DataChannelEvent::OnOpen => start_voice(state.clone()),
 
            DataChannelEvent::OnMessage(msg) if !msg.is_string => {

                let voice = state.read().unwrap().voice.clone();
                let Some(voice) = voice else { continue };

                if owner {
                    // play audio on the hosts side
                    let (muted, gain) = {
                        let st = state.read().unwrap();
                        (st.plr_muted.get(&peer_username).copied().unwrap_or(false),
                        st.plr_gain.get(&peer_username).copied().unwrap_or(1.0))
                    };
                    if !muted {
                        let v = voice.lock().unwrap();
                        v.play(&peer_username, &msg.data);
                        v.set_volume(&peer_username, gain);
                    }

                    // make audio packet for peers
                    let out = with_name(&peer_username, &msg.data);

                    // get all peers execpt the one who sent the audio packet
                    let others: Vec<_> = state.read().unwrap().vdcs.iter()
                        .filter(|(name, _)| name.as_str() != peer_username)
                        .map(|(_, dc)| Arc::clone(dc))
                        .collect();

                    // boardcast audio to other people
                    for dc in others { let _ = dc.send(out.clone()).await; }

                } else if let Some((name, opus)) = split_name(&msg.data) {
                    // play the audio on peer side
                    let (muted, gain) = {
                        let st = state.read().unwrap();
                        (st.plr_muted.get(name).copied().unwrap_or(false),
                        st.plr_gain.get(name).copied().unwrap_or(1.0))
                    };
                    if !muted {
                        let v = voice.lock().unwrap();
                        v.play(name, opus);
                        v.set_volume(name, gain);
                    }
                }
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
    
    // look if nobody else but the owner left and if so, stop the audio for the peer, because the room closed

    let nobody_left = {
        let mut st = state.write().unwrap();
        st.vdcs.remove(&peer_username);
        if let Some(v) = &st.voice { v.lock().unwrap().remove(&peer_username); }
        st.vdcs.is_empty()
    };

    if !owner || nobody_left {
        stop_voice(state);
    }
}