//! What Kuana asks of the operating system that the crates it uses don't
//! offer: keeping the computer awake while an agent works (`power`),
//! asking whether it may notify (`notify`; the notifications are GPUI's), and
//! dictation (`dictation`). GPUI-free,
//! like `kuana-core`, and apart from it so the remote server doesn't carry
//! these frameworks; on its own it can also be checked for the other systems
//! from one machine (`cargo check -p kuana-os --target x86_64-pc-windows-msvc`).

pub mod dictation;
pub mod notify;
pub mod power;
