rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc

cargo build --release -p crabpaste-cli --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-cli --target aarch64-pc-windows-msvc

cargo tauri build --target x86_64-pc-windows-msvc --no-bundle
cargo tauri build --target aarch64-pc-windows-msvc --no-bundle
