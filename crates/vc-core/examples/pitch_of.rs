//! Prints the pitch of recordings: `cargo run --example pitch_of -- a.wav b.wav`

fn main() {
    for p in std::env::args().skip(1) {
        match vc_core::codec::read(p.as_ref(), |_| true) {
            Ok(a) => match vc_core::pitch::of(&vc_dsp::resample::convert(&a.samples, a.rate, vc_core::level::RATE)) {
                Some(r) => println!("{p} {:.1} {:.1} {:.1}", r.low, r.median, r.high),
                None => println!("{p} - too little voiced speech"),
            },
            Err(e) => println!("{p} - {e}"),
        }
    }
}
