//! Decode a recorded modem WAV (e.g. `harmonium call --record-rx`) with the default modem
//! and print the receiver statistics: `cargo run --release --example decode_wav -- rx.wav`.

use channel_sim::{PhyChoice, modem_config};
use harmonium_modem::Receiver;

fn phy_of(name: &str) -> PhyChoice {
    match name {
        "ofdm" => PhyChoice::Ofdm,
        "mfsk" => PhyChoice::Mfsk,
        "pseudo-speech" | "pseudo" => PhyChoice::PseudoSpeech,
        other => panic!("unknown phy {other}; use ofdm|mfsk|pseudo-speech"),
    }
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: decode_wav <file.wav> [phy=ofdm]");
    let phy = std::env::args().nth(2).map_or(PhyChoice::Ofdm, |s| phy_of(&s));
    let mut reader = hound::WavReader::open(&path)?;
    let samples: Vec<f32> = match reader.spec().sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<Result<_, _>>()?,
    };
    let mut rx = Receiver::new(modem_config(phy));
    let mut packets = 0usize;
    for chunk in samples.chunks(960) {
        packets += rx.push(chunk).len();
    }
    let s = rx.stats();
    println!(
        "{path}: frames_ok={} frames_failed={} packets={packets} pre_fec_ber={:.4}",
        s.frames_ok,
        s.frames_failed,
        s.pre_fec_ber()
    );
    Ok(())
}
