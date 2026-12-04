# First Short

This produces one vertical MP4 on your machine. You upload it yourself in YouTube Studio. The commands below were run as part of the macOS release audit. They do not call an AI service.

## Install

1. Install Rust from https://rustup.rs. Check it with `cargo --version`.
2. Install FFmpeg.
   - macOS: `brew install ffmpeg`
   - Windows: `winget install Gyan.FFmpeg`, then open a new terminal.
3. Check both tools:

```bash
ffmpeg -version
ffprobe -version
```

4. From this repository:

```bash
cargo build --release
```

macOS binary: `./target/release/shorts-engine`

Windows binary: `.\target\release\shorts-engine.exe`

The examples use `shorts-engine`. On Windows, substitute the `.exe` path until you copy it onto your `PATH`.

## Create the project

```bash
shorts-engine init ./night-watch --name night-watch --template survival
```

This creates `project.json`, an empty `manifest.json`, and folders for scenes, audio, subtitles, characters, thumbnails, and output. The scene files are not created yet. `validate` fails until they exist. That is expected.

The survival template expects:

```text
scenes/setup.mp4
scenes/attempt.mp4
scenes/result.mp4
```

## Add your files

Put each finished clip outside the project, named `setup.mp4`, `attempt.mp4`, and `result.mp4`, then import them:

```bash
shorts-engine assets import ./night-watch --type scene_video --file ./incoming/setup.mp4 --scene setup
shorts-engine assets import ./night-watch --type scene_video --file ./incoming/attempt.mp4 --scene attempt
shorts-engine assets import ./night-watch --type scene_video --file ./incoming/result.mp4 --scene result
shorts-engine assets import ./night-watch --type voiceover --file ./incoming/voiceover.wav
shorts-engine assets import ./night-watch --type background_music --file ./incoming/music.wav
shorts-engine assets import ./night-watch --type sound_effect --file ./incoming/sfx-hit.wav
shorts-engine assets import ./night-watch --type subtitle --file ./incoming/captions.srt
shorts-engine characters add ./night-watch --id host --name Host --image ./incoming/host.png
shorts-engine assets import ./night-watch --type thumbnail --file ./incoming/cover.png --id cover
```

Import copies the file into the project. It does not change `project.json`. A second import of the same destination fails instead of overwriting the first copy.

Open `project.json` and add the mix. Leave the `scenes` array as `init` wrote it.

```json
{
  "name": "night-watch",
  "scenes": [
    { "id": "setup", "file": "scenes/setup.mp4" },
    { "id": "attempt", "file": "scenes/attempt.mp4" },
    { "id": "result", "file": "scenes/result.mp4" }
  ],
  "audio": {
    "voiceover": "audio/voiceover.wav",
    "music": "audio/music.wav",
    "music_volume": 0.25,
    "effects": [
      { "file": "audio/sfx-hit.wav", "start_ms": 200, "volume": 0.8 }
    ]
  },
  "subtitles": {
    "file": "subtitles/captions.srt",
    "font_size": 48
  }
}
```

If burn-in cannot find a system font, set `subtitles.font_file` to a `.ttf` or `.otf` path.

## Check and render

```bash
shorts-engine assets verify ./night-watch
shorts-engine validate ./night-watch
shorts-engine inspect ./night-watch
shorts-engine render ./night-watch --profile preview
shorts-engine qc ./night-watch/output/night-watch-preview.mp4
```

`inspect` prints each scene's resolution, duration, frame rate, and codec. `render` writes `output/night-watch-preview.mp4` at 1080x1920, 30 fps, H.264, and AAC. `qc` prints `PASS` when the file matches that contract.

Use `--profile production` for the 12 Mbps encode. If that output file already exists, delete it yourself before rendering again. The engine will not replace it.

## Publish by hand

```bash
shorts-engine publish prepare ./night-watch \
  --title "Night watch" \
  --description "A short about the night shift." \
  --thumbnail cover \
  --tag roblox
```

Copy `output/publishing/title.txt`, `description.txt`, and `tags.txt` into YouTube Studio, along with the MP4 and `thumbnails/cover.png`. The checklist's `[manual]` lines are the audience setting and the upload.

After the video is on YouTube:

```bash
shorts-engine publish status ./night-watch --set uploaded
shorts-engine publish status ./night-watch --set published \
  --url https://www.youtube.com/shorts/VIDEO_ID
shorts-engine analytics record ./night-watch --date 2026-12-03 --views 1200
shorts-engine analytics report ./night-watch
```

The report is written under `output/` as one JSON file and one CSV file. Numbers you leave out stay empty. They are not stored as zero.
