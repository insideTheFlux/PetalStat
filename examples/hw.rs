//! Prints what the hardware monitor (HWiNFO) reports. `cargo run --example hw`.
fn main() {
    match petalstat::platform::current().hw_sensors() {
        Ok(r) => {
            println!("{} readings", r.len());
            println!("{:?}", petalstat::sensors::select(&r));
        }
        Err(e) => println!("error: {e}"),
    }
}
