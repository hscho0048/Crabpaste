rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc

cargo build --release -p clipmesh-gui -p clipmesh-cli --target x86_64-pc-windows-msvc
cargo build --release -p clipmesh-gui -p clipmesh-cli --target aarch64-pc-windows-msvc
