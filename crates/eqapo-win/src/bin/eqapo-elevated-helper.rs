//! Accept exactly one typed audio request, never a path or setup operation.
#[cfg(windows)]
fn run() -> Result<i32, String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [op, hex] = args.as_slice() else {
        return Err("Expected an audio command".into());
    };
    if !hex.is_ascii() || hex.len() % 2 != 0 {
        return Err("Invalid encoding".into());
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let command = eqapo_win::audio_command(
        op,
        &String::from_utf8(bytes).map_err(|e| e.to_string())?
    )?;
    eqapo_win::registry_win::execute(command)
}

fn main() {
    #[cfg(windows)]
    std::process::exit(
        run().unwrap_or_else(|e| {
            eprintln!("{e}");
            match e.as_str() {
                "endpoint_removed" => 2,
                "service_locked" => 3,
                "verification_failed" => 4,
                "Finish or cancel the active wizard first" => 5,
                _ => 1,
            }
        })
    );
    #[cfg(not(windows))]
    std::process::exit(1)
}
