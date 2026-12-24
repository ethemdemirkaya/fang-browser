<img src="assets/brand/banner.png" alt="Fang">

# Fang

A web browser for Windows with its own engine, written from scratch in Rust. The goal is to use as little RAM as possible.

> **Early experiment.** Fang shows many pages without forms and scripts. It has no JavaScript yet, and nobody has reviewed its sandbox, so do not use it for accounts, banking or sites you do not trust.

## Goals
- Our own HTML, CSS, layout and painting code: no Chromium, no WebView
- A memory limit for every tab
- Built-in ad and tracker blocking
- No telemetry and no required account

## Build
You need [Rust](https://rustup.rs) on Windows.

```
cargo run --release -- https://example.com
```

## Plan
The plan is in Turkish: [plan](docs/PLAN.md), [feature list](docs/OZELLIKLER.md), [coverage](docs/KAPSAMA.md), [security](docs/GUVENLIK.md).

Fang is not affiliated with Brave Software. The plan uses Brave's feature set as a reference.

## License
[MPL-2.0](LICENSE)
