# DeepFilterNet3

Speech enhancement network by Hendrik Schröter and contributors, https://github.com/Rikorose/DeepFilterNet,
MIT or Apache-2.0.

`dfn3.bin`, the layout of the network and its signal processing come from the crate `dfn3_rs` 0.1.2,
https://github.com/TanixLu/dfn3_rs, MIT or Apache-2.0. SHA-256 of the weights:
`6f6148765e2ded639370d7ee6b4e6a39989c7900986461ac0cd826459904cd4e`.

Changed here: one set of matrix kernels in safe, portable Rust that the compiler turns into NEON or AVX2 (the
original is ten times slower on Apple Silicon), weights expanded to 32 bits when loaded, a smaller interface.
