// macOS 12.0 a 12.2 não tem o ScreenCaptureKit: com link fraco o binário abre mesmo assim e responde "indisponivel"
// (em vez de o dyld matar o processo antes do main).
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-weak_framework,ScreenCaptureKit");
    }
}
