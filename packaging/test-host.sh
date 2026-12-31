#!/usr/bin/env bash
set -euo pipefail

test -s src-tauri/Cargo.lock
if command -v git >/dev/null && test -e .git; then
  git ls-files --error-unmatch src-tauri/Cargo.lock
fi
cargo test --workspace --locked --offline
cd src-tauri
cargo fetch --locked
metadata=$(mktemp)
trap 'rm -f "$metadata"' EXIT
cargo metadata --locked --format-version 1 > "$metadata"
grep -o '"source":[^,]*' "$metadata" | awk '
  $0 == "\"source\":null" {next}
  $0 != "\"source\":\"registry+https://github.com/rust-lang/crates.io-index\"" {print; exit 1}
  {external++}
  END {if (!external) exit 1}'

source_dir() {
  grep -o '"manifest_path":"[^"]*/'"$1"'/Cargo.toml"' "$metadata" |
    cut -d '"' -f4 | sed 's|Cargo.toml$|src|'
}
runtime=$(source_dir tauri-runtime-2.13.1)
dispatcher=$(source_dir tauri-runtime-wry-2.14.0)/lib.rs
wry=$(source_dir wry-0.58.3)/lib.rs

methods() {
  awk -v header="$1" 'index($0, header) {active=1}
    active && /^  fn / {split($2, name, "[<(]"); print name[1]}
    /^}/ {active=0}' "$2" | sort -u
}
required=$(methods 'pub trait WebviewDispatch<' "$runtime/lib.rs")
implemented=$(methods 'WebviewDispatch<T> for WryWebviewDispatcher<T>' "$dispatcher")
grep -x eval_script_with_callback <<< "$required"
diff -u <(echo "$required") <(echo "$implemented")
count=$(wc -l <<< "$required")
echo "$count dispatcher methods match"
test "$count" -eq 31

# Wry 0.58.3 requires Fn + 'static without Send or Sync for this move closure.
grep -A2 'pub fn with_new_window_req_handler(' "$wry" |
  grep -F "callback: impl Fn(String, NewWindowFeatures) -> NewWindowResponse + 'static,"
grep -F 'type NewWindowHandler = dyn Fn(Url, NewWindowFeatures) -> NewWindowResponse + Send;' "$runtime/webview.rs"
grep -F 'pub new_window_handler: Option<Box<NewWindowHandler>>' "$runtime/webview.rs"
closure=$(sed -n '/if let Some(new_window_handler) = pending.new_window_handler/,/^    });/p' "$dispatcher")
for capture in 'let context = context.clone();' 'with_new_window_req_handler(move |url, features|' \
  'let response = new_window_handler(' 'let windows = &context.main_thread.windows.0;'; do
  grep -F "$capture" <<< "$closure"
done
