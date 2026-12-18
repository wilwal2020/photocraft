//! Ask Google about both Nano Bananas with the saved API key (free: nothing is generated), to check
//! a setup. The key itself is never printed.
//!
//! ```sh
//! cargo run -p photocraft-ml --example nano_banana_check
//! ```

fn main() {
    println!("key: {:?}", photocraft_ml::gemini::key_source());
    use photocraft_ml::gemini::Version;
    for v in [Version::V2_1, Version::V3] {
        match photocraft_ml::gemini::check(v) {
            Ok(answer) => println!("{}: {answer}", v.name()),
            Err(e) => println!("{}: error: {e}", v.name()),
        }
    }
}
