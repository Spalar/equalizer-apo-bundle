//! Separate, setup-only UAC target.
fn main() {
    #[cfg(windows)]
    std::process::exit(
        eqapo_win::installer::setup().unwrap_or_else(|e| {
            eprintln!("{e}");
            1
        })
    );
    #[cfg(not(windows))]
    std::process::exit(1)
}
