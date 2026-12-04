//! Spike S1 (card 02): the Voyager link through zapp-core. Throwaway; the findings live in
//! `specs/SPEC.md` "Spike findings" > S1.
//!
//! cargo run --example spike_voyager -- listen 30   # print every event for 30 s
//! cargo run --example spike_voyager -- time 1      # layer 1 on and off, 50 round trips

use std::time::{Duration, Instant};

use zapp_core::device::{find_keyboard, ids::ZSA_VID};
use zapp_core::hid::CMD_SET_LAYER;
use zapp_core::{HidConnection, HidEvent};

const ROUNDS: usize = 50;
const WAIT: Duration = Duration::from_secs(1);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, n] = args.as_slice() else { usage() };
    let n: u64 = n.parse().unwrap_or_else(|_| usage());

    let found = find_keyboard().expect("no ZSA keyboard on USB");
    println!(
        "{} pid {:#06x}, USB serial {:?}",
        found.keyboard, found.pid, found.serial
    );
    let conn = HidConnection::open(ZSA_VID, found.pid).expect("cannot open the raw HID interface");
    let start = Instant::now();
    match mode.as_str() {
        "listen" => listen(&conn, start, Duration::from_secs(n)),
        "time" => time(
            &conn,
            start,
            u8::try_from(n).expect("a layer from 1 to 255"),
        ),
        _ => usage(),
    }
    conn.close();
}

fn usage() -> ! {
    eprintln!("usage: spike_voyager listen <seconds> | spike_voyager time <layer>");
    std::process::exit(2)
}

/// Prints every event with milliseconds since the session opened.
fn listen(conn: &HidConnection, start: Instant, until: Duration) {
    while start.elapsed() < until {
        if let Some(event) = conn.recv_timeout(Duration::from_millis(100)) {
            println!("{:>7} ms {event:?}", start.elapsed().as_millis());
            if event == HidEvent::Disconnected {
                return;
            }
        }
    }
}

fn time(conn: &HidConnection, start: Instant, layer: u8) {
    listen(conn, start, Duration::from_secs(1)); // the handshake

    // Does [1, n] replace the layer stack (layer_move) or add to it (layer_on)? Card 11 needs it.
    conn.send(CMD_SET_LAYER, &[1, layer]);
    wait_layer(conn, layer);
    conn.send(CMD_SET_LAYER, &[1, 0]);
    println!(
        "[1, 0] after [1, {layer}] brings layer 0 back: {}",
        wait_layer(conn, 0)
    );
    conn.send(CMD_SET_LAYER, &[0, layer]);
    wait_layer(conn, 0);

    let mut times = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let sent = Instant::now();
        conn.send(CMD_SET_LAYER, &[1, layer]);
        if wait_layer(conn, layer) {
            times.push(sent.elapsed());
        } else {
            println!("no LayerChanged({layer}) within {WAIT:?}");
        }
        conn.send(CMD_SET_LAYER, &[0, layer]);
        wait_layer(conn, 0);
    }
    times.sort();
    match (times.first(), times.last()) {
        (Some(min), Some(max)) => println!(
            "{} of {ROUNDS} round trips: min {min:?}, median {:?}, max {max:?}",
            times.len(),
            times[times.len() / 2]
        ),
        _ => println!("no round trip completed"),
    }
}

/// True once `LayerChanged(layer)` arrives within `WAIT`; other events are dropped.
fn wait_layer(conn: &HidConnection, layer: u8) -> bool {
    let deadline = Instant::now() + WAIT;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match conn.recv_timeout(left) {
            Some(HidEvent::LayerChanged(l)) if l == layer => return true,
            Some(_) => {}
            None => return false,
        }
    }
    false
}
