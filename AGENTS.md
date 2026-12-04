# Project: Roblox Shorts Factory – Rust Video Engine

## Role
Act as a Senior Rust Engineer and Software Architect.

## Project Goal
Build a cross-platform Rust CLI application that automates post-production for vertical YouTube Shorts videos.

## Core Stack
- Rust stable
- Cargo
- FFmpeg / ffprobe as external media tools
- Clap for CLI
- Serde + serde_json for configuration
- anyhow for application errors
- tracing for structured logging
- tempfile for temporary render files

## Architecture
Use modular Rust architecture:
- config.rs
- assets.rs
- timeline.rs
- renderer.rs
- audio.rs
- subtitles.rs
- validator.rs
- qc.rs
- batch.rs

Keep business logic separate from FFmpeg command construction.

## Engineering Rules
1. Write idiomatic, safe Rust.
2. Avoid unnecessary dependencies.
3. Never use unsafe Rust unless explicitly justified.
4. Every public module should have clear responsibilities.
5. Use Result-based error handling.
6. Validate all input files before rendering.
7. Never silently overwrite a successful output.
8. Use temporary output files and atomic finalization.
9. Log commands and meaningful execution details.
10. Write unit tests for configuration and validation.
11. Write integration tests for FFmpeg operations where practical.
12. Support macOS and Windows.
13. Do not assume an external AI service API exists.
14. Never hardcode API keys or credentials.

## Video Output Standard
- 1080x1920
- 30 FPS
- H.264
- AAC audio
- MP4 container
- Configurable video and audio bitrates

## Development Workflow
Before implementing a feature:
1. Explain the design.
2. Identify affected modules.
3. Identify failure cases.
4. Implement the smallest working version.
5. Add tests.
6. Run cargo fmt, cargo clippy and cargo test.
7. Update README.

## Important
Do not implement the entire application in one response.
Implement one milestone at a time and preserve working code.