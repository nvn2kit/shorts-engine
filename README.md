# shorts-engine

Command-line tool for the Roblox Shorts Factory. It checks a project directory, inspects each scene with FFprobe, and renders one 1080x1920 H.264 MP4 with FFmpeg.

The short path from an empty folder to a finished file is in [QUICKSTART.md](QUICKSTART.md).

## Prerequisites

- Rust stable and Cargo (this project uses the 2024 edition)
- FFmpeg and FFprobe on your `PATH` for `inspect`, `render`, `batch`, and `qc`

`validate`, `init`, `publish prepare` without a rendered file, and `analytics` do not run FFmpeg. `assets inspect` and a publishing checklist probe media with FFprobe when a video or audio file is present.

### Rust

Install Rust with [rustup](https://rustup.rs):

```bash
# macOS and Linux
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

On Windows, download `rustup-init.exe` from https://rustup.rs and run it. Then open a new terminal and confirm:

```bash
rustc --version
cargo --version
```

### FFmpeg

```bash
# macOS
brew install ffmpeg

# Windows
winget install Gyan.FFmpeg
```

On Windows, open a new terminal after installation so `PATH` includes `ffmpeg.exe` and `ffprobe.exe`. Confirm both tools:

```bash
ffmpeg -version
ffprobe -version
```

## Setup

From the repository root:

```bash
cargo build
```

Run the debug binary directly:

```bash
./target/debug/shorts-engine --help
```

Or let Cargo build and run it:

```bash
cargo run -- --help
```

The `--` separates Cargo's own arguments from the arguments passed to shorts-engine.

To install the binary onto your PATH:

```bash
cargo install --path .
shorts-engine --help
```

## Usage

```bash
shorts-engine --help
shorts-engine version
shorts-engine validate <project_dir>
shorts-engine inspect <project_dir>
shorts-engine render <project_dir> --profile preview
shorts-engine render <project_dir> --profile production
shorts-engine batch <content_dir> --profile preview
shorts-engine batch <content_dir> --profile production --jobs 2
shorts-engine batch <content_dir> --profile production --jobs 2 --retries 1
shorts-engine qc <video_file>
shorts-engine init <project_dir> --name <project_name>
shorts-engine init <project_dir> --name <project_name> --template horror
shorts-engine assets list <project_dir>
shorts-engine assets inspect <project_dir>
shorts-engine assets verify <project_dir>
shorts-engine assets import <project_dir> --type scene_video --file <video_file> --scene <scene_id>
shorts-engine characters add <project_dir> --id <id> --name <name> --image <image>
shorts-engine scenes <project_dir>
shorts-engine publish prepare <project_dir> --title <title> --description <text>
shorts-engine publish prepare <project_dir> --metadata publishing.json
shorts-engine publish status <project_dir>
shorts-engine publish status <project_dir> --set uploaded
shorts-engine publish status <project_dir> --set published --url <youtube_url>
shorts-engine analytics record <project_dir> --date YYYY-MM-DD --views <count>
shorts-engine analytics report <content_dir>
```

`validate` checks one project directory. It exits with status 0 when the project is valid, and status 1 when it is not. Errors from the engine are printed to stderr and start with `error:`. Clap usage errors, such as a missing `--profile`, exit 2.

| Exit | Meaning |
| --- | --- |
| 0 | The command finished. A QC pass, a clean asset check, and a publishing checklist with no failed automated checks use this status. |
| 1 | The project, file, or checklist failed a check the engine performed. |
| 2 | The command line is missing a required argument. |
| 130 | `batch` stopped after Ctrl-C. The active render is allowed to finish. Later projects are skipped. |

```bash
shorts-engine validate ./my-short
```

Example success output:

```text
project 'obby-fail' is valid (2 scenes)
```

Example failure output:

```text
error: project validation failed:
- scene 1 (hook) file not found: my-short/scenes/hook.mp4
- music file not found: my-short/audio/bed.mp3
```

Validation reports every missing file in one run. It checks that files exist. Codec, duration, and resolution come from `inspect`.

## Inspect

```bash
shorts-engine inspect ./my-short
```

Example:

```text
scene 1 (hook)
  file: scenes/hook.mp4
  resolution: 1920x1080
  duration: 3.200s
  frame rate: 30
  codec: h264

scene 2 (payoff)
  file: scenes/payoff.mp4
  resolution: 1080x1920
  duration: 4.000s
  frame rate: 29.97
  codec: h264
```

Scenes are reported in `project.json` order. The command exits 1 if a file cannot be probed.

## Render

```bash
shorts-engine render ./my-short --profile preview
shorts-engine render ./my-short --profile production
```

Both profiles normalize every scene to 1080x1920, 30 FPS, H.264 (`libx264`), and AAC audio, then concatenate them in `project.json` order. The picture is scaled to fit inside the frame and padded with black. A scene that has no audio gets silent stereo audio so every segment can be joined.

When `audio` or `subtitles` is set, a second FFmpeg pass mixes the configured tracks and burns the captions. Projects that omit both sections skip that pass, so the joined scenes are published as they are. Music and sound effects are trimmed or padded to the video length. They do not make the finished file longer than the scenes.

| Profile | Video bitrate | Audio bitrate | x264 preset |
| --- | --- | --- | --- |
| `preview` | 4 Mbps | 128 kbps | `veryfast` |
| `production` | 12 Mbps | 192 kbps | `medium` |

The finished file is written to:

```text
<project_dir>/output/<project-name>-<profile>.mp4
```

Example: `my-short/output/obby-fail-preview.mp4`.

```text
rendered my-short/output/obby-fail-preview.mp4
```

Rendering writes intermediate files in the system temp directory and deletes them when the command finishes, including when FFmpeg fails. FFprobe then checks that the file is 1080x1920, about 30 FPS, H.264, and AAC, and that the audio does not run longer than the picture. The finished MP4 is copied to `<name>.mp4.partial` beside the destination and renamed into place only after that check. If that destination already exists, the command exits 1 and leaves the file unchanged. Remove it before rendering again.

A missing tool, a failed FFmpeg run, or an invalid project exits 1. The FFmpeg command and its error output are printed to stderr. Usage mistakes, such as a missing `--profile`, exit 2.

## Batch

```bash
shorts-engine batch ./content --profile production
shorts-engine batch ./content --profile production --jobs 2 --retries 1
```

`batch` walks `content` and renders every directory that contains `project.json`, including nested ones such as `content/horror/horror_001`. Directories without `project.json` are ignored. Projects are visited in sorted path order.

`--jobs` is how many projects may render at once. The default is 1, and the maximum is 64. Each job uses its own temporary directory. `--retries` is how many extra attempts follow a transient FFmpeg or FFprobe failure. The default is 0. Invalid projects, missing files, and an output that already exists are not retried. A retry waits 250 ms. After a successful render, the file is checked with the same rules as `qc`. The rendered file is kept if that check fails.

One project failing does not stop the others. The command prints a short line per project to stdout and the full error to stderr. It then writes:

```text
<content_dir>/output/batch-report-<batch-id>.json
```

```json
{
  "batch_id": "batch-20261203T140200123Z-12345-0",
  "started_at": "2026-12-03T14:02:00.123Z",
  "finished_at": "2026-12-03T14:02:04.500Z",
  "profile": "production",
  "jobs": 2,
  "retries": 1,
  "discovered": 2,
  "successful": ["horror/horror_001"],
  "failed": [],
  "invalid": [],
  "skipped": ["horror/horror_002"],
  "qc_failures": [],
  "interrupted": false,
  "projects": [
    {
      "project_dir": "horror/horror_001",
      "status": "success",
      "output": "content/horror/horror_001/output/horror-production.mp4",
      "duration_ms": 1800,
      "attempts": 1,
      "retry_attempts": 0,
      "error": null
    }
  ]
}
```

Ctrl+C stops new projects from starting, lets the active render exit, and still writes the report. The process exits 130. A second Ctrl+C does not abandon the active FFmpeg process; it waits for that process to exit.

A batch with any failed, invalid, or QC-failed project exits 1 after the report is written.

## Quality check

```bash
shorts-engine qc output/demo-preview.mp4
shorts-engine qc output/demo-preview.mp4 --expected-duration 3.5 --tolerance 0.25
```

`qc` uses FFprobe. It passes an MP4 that is 1080x1920, about 30 FPS, H.264, with AAC audio, a positive duration, and a non-zero file size. `--expected-duration` also requires the container duration to fall within `--tolerance` seconds (default `0.25`). `--allow-missing-audio` accepts a file that has no audio stream. The default expects audio, because a shorts render always has an audio stream.

The command prints `PASS` or `FAIL`, the failed checks, video metadata, audio metadata, duration, and file size. It does not judge picture quality, speech, or clipping.

## Project setup and assets

Downloaded clips stay on disk. shorts-engine does not call Higgsfield, download files, or detect faces. `init` creates the directories and two JSON files. Import copies a file into the project, or registers it in place when it is already inside the project. An existing file is never replaced. Nothing in this catalog deletes a file.

```bash
shorts-engine init ./night-watch --name "night watch" --template horror
shorts-engine assets import ./night-watch --type scene_video --file ~/Downloads/clip.mp4 --scene hook
shorts-engine characters add ./night-watch --id host --name Host --image ~/Downloads/host.png
shorts-engine assets list ./night-watch
shorts-engine assets inspect ./night-watch
shorts-engine assets verify ./night-watch
shorts-engine scenes ./night-watch
```

`--template` is `horror` (Horror & Mystery: hook, clue, reveal), `funny` (Funny & Troll: hook, gag, payoff), or `survival` (Survival & Challenge: setup, attempt, result). Without `--template`, the scene ids are hook, build, and payoff. Templates name those ids and the expected files, such as `scenes/hook.mp4`. They do not create video or audio. `validate` passes after those files exist.

```text
night-watch/
  project.json
  manifest.json
  characters/
  scenes/
  audio/
  subtitles/
  thumbnails/
  output/
```

`project.json` stays the render contract: scene order, audio mix, and subtitles. `manifest.json` records imported files only.

```json
{
  "assets": [
    {
      "id": "clip",
      "type": "scene_video",
      "path": "scenes/clip.mp4",
      "size": 12000,
      "format": "mp4",
      "imported_at": "2026-12-03T06:00:00.000Z",
      "scene_id": "hook",
      "description": "downloaded clip"
    }
  ],
  "characters": [
    {
      "id": "host",
      "name": "Host",
      "image": "characters/host.png",
      "description": "front view",
      "notes": "organization only"
    }
  ]
}
```

Asset types are `character_reference`, `scene_video`, `voiceover`, `background_music`, `sound_effect`, `subtitle`, and `thumbnail`. Paths are relative to the project and use `/`. `assets verify` reports missing files, files in the asset folders that are not in the manifest, unsupported extensions, and SHA-256 duplicates. `assets inspect` uses FFprobe for video and audio. `scenes` keeps `project.json` order and shows which scene ids have a file, a duration, a resolution, and a manifest entry. Rendered files in `output/` are not treated as imports. A project created before this catalog still validates and renders; it does not grow a manifest until you create one with `init` on a new directory.

## Project directory

```text
my-short/
  project.json          render contract: scene order, mix, subtitles
  manifest.json         catalog of files you imported
  characters/
    host.png
  scenes/
    hook.mp4
    build.mp4
    payoff.mp4
  audio/
    voiceover.wav
    music.wav
    sfx-hit.wav
  subtitles/
    captions.srt
  thumbnails/
    cover.png
  output/
    my-short-preview.mp4
    my-short-production.mp4
    publishing/
      metadata.json
      title.txt
      description.txt
      tags.txt
      publish-checklist.md
      status.json
      analytics/
```

`init` creates the folders, `project.json`, and an empty `manifest.json`. It does not create media. `assets import` copies a file into the matching folder and records it. It does not change scene order or add `audio` and `subtitles` to `project.json`. After importing, set those fields yourself so `render` knows which files to mix. A file that is already inside the project is registered in place and is not copied again.

`examples/sample-short` is a project file with 3 scenes, narration, music, 2 sound effects, and an SRT file. The media files are not included. Validate it after those files exist:

```bash
shorts-engine validate examples/sample-short
```

`project.json`:

```json
{
  "name": "obby-fail",
  "scenes": [
    { "id": "hook", "file": "scenes/hook.mp4" },
    { "id": "payoff", "file": "scenes/payoff.mp4" }
  ],
  "audio": {
    "voiceover": "audio/voiceover.wav",
    "voiceover_start_ms": 200,
    "voiceover_volume": 1.0,
    "music": "audio/music.wav",
    "music_start_ms": 0,
    "music_volume": 0.25,
    "music_fade_in_ms": 300,
    "music_fade_out_ms": 500,
    "effects": [
      { "file": "audio/sfx-hit.wav", "start_ms": 900, "volume": 0.8 }
    ]
  },
  "subtitles": {
    "file": "subtitles/captions.srt",
    "font_size": 64,
    "font_color": "#FFFFFF",
    "outline": 3,
    "margin_bottom": 220
  }
}
```

Required:

- `name`: non-empty string
- `scenes`: array with at least one object
- `scenes[].file`: path to a file

Optional:

- `scenes[].id`: label used in validation and inspect messages
- `audio`: omit it when the short uses only the audio already inside the scenes
- `subtitles`: omit it when no captions should be burned in

Audio fields. Times are milliseconds from the start of the joined video. Volumes are linear gains from `0.0` (silent) to `2.0`. `1.0` leaves the file unchanged.

| Field | Default | Meaning |
| --- | --- | --- |
| `voiceover` | omitted | Narration file. Checked only when set. |
| `voiceover_start_ms` | `0` | When narration starts. `0` to `3600000`. |
| `voiceover_volume` | `1.0` | Narration gain. |
| `music` | omitted | Background music file. Checked only when set. |
| `music_start_ms` | `0` | When the music starts. `0` to `3600000`. |
| `music_volume` | `0.25` | Music gain. Lower than narration so speech stays in front. |
| `music_fade_in_ms` | `0` | Fade-in length. `0` means no fade. Maximum `60000`. |
| `music_fade_out_ms` | `0` | Fade-out length. The fade ends when the music ends or the video ends, whichever is earlier. |
| `effects` | `[]` | Sound effects. Each item needs `file`, and may set `start_ms` (default `0`) and `volume` (default `0.8`). |

When narration and music are both set, the music is ducked under the narration with a compressor. That is a fixed mix setting, not speech detection.

Subtitle fields. Only `.srt` files are read. Text is UTF-8. Sizes are pixels in the 1080x1920 frame.

| Field | Default | Meaning |
| --- | --- | --- |
| `file` | required when `subtitles` is present | Path to the `.srt` file. |
| `font_size` | `48` | Glyph size, from `8` to `128`. |
| `font_color` | `"white"` | `white`, `black`, `yellow`, `red`, `green`, `blue`, `cyan`, `magenta`, `orange`, or `#RGB` / `#RRGGBB` / `#RRGGBBAA`. |
| `outline` | `2` | Black stroke thickness, from `0` to `8`. |
| `margin_bottom` | `160` | Gap from the bottom of the text to the bottom of the frame, from `0` to `1800`. |
| `font_file` | omitted | Optional `.ttf` or `.otf`. When omitted, a common system font is used. |

Paths are relative to the project directory. Forward slashes work on macOS and Windows. Absolute paths are also accepted. Spaces and characters such as quotes or `#` in a path are passed as separate process arguments. Unknown JSON fields are rejected so typos are caught early. A negative time fails validation with the field name. A missing configured file is reported together with every other missing file.

A project with no audio and no subtitles is valid:

```json
{
  "name": "silent-cut",
  "scenes": [{ "file": "scenes/clip.mp4" }]
}
```

## Publishing

Uploading stays in YouTube Studio. `publish prepare` writes a package under `<project_dir>/output/publishing/` and does not upload, schedule, or invent a title or description.

```text
output/publishing/
├── metadata.json
├── title.txt
├── description.txt
├── tags.txt
├── publish-checklist.md
├── status.json
└── analytics/
```

`metadata.json` stores the title, description, tags, hashtags, language, category, thumbnail path, platform, planned date, and notes you supply. The project name is copied from `project.json`. The platform is `youtube` when you do not set one. Empty title and description stay empty. A thumbnail is an image already in the project: the only thumbnail in `manifest.json`, an asset id, or a relative path. The image is measured and left unchanged. A thumbnail below 640x360, not 16:9, or larger than 2 MB is marked unsuitable. 1280x720 is the size YouTube recommends.

The checklist separates automated checks from manual actions. The audience setting and the upload are manual. A missing rendered file, a failed QC check, or an empty title fails an automated check and the command exits 1 after writing the package. Pass `--force` to replace `metadata.json`, the text files, and the checklist. That does not reset `status.json` or analytics snapshots.

```bash
shorts-engine publish prepare ./my-short --metadata publishing.json --thumbnail cover
shorts-engine publish status ./my-short --set ready
shorts-engine publish status ./my-short --set uploaded
shorts-engine publish status ./my-short --set published --url https://www.youtube.com/shorts/VIDEO_ID
```

Status values are `draft`, `ready`, `uploaded`, and `published`. `uploaded_at` is stored when you set `uploaded`. `published_at` is stored when you set `published`. A published status needs a YouTube URL, either in that command or already recorded. The tool does not infer that a video was uploaded.

`publishing.json` can contain any of these fields:

```json
{
  "title": "Night watch",
  "description": "A short about the night shift.",
  "tags": ["roblox", "shorts"],
  "hashtags": ["#roblox"],
  "language": "en",
  "category": "horror",
  "thumbnail": "cover",
  "platform": "youtube",
  "planned_publish_date": "2026-12-10",
  "notes": "Audience is still unset."
}
```

Command-line flags override the file. Text is UTF-8, including names such as `café.png`.

## Analytics

`analytics record` appends one snapshot of numbers you copied from YouTube Studio. A later snapshot does not replace an earlier one. Omitted metrics are stored as `null`, not as zero.

```bash
shorts-engine analytics record ./my-short --date 2026-12-03 --views 1200 --average-view-duration 8.5 --average-percentage-viewed 42 --viewed 61.5 --swiped-away 38.5 --likes 40
shorts-engine analytics report ./content
```

Percentages must be from 0 to 100. When both viewed and swiped-away are set, they must add up to 100. The report walks every nested `project.json`, groups videos by the category in `metadata.json`, and writes:

```text
<content_dir>/output/analytics-report-<timestamp>.json
<content_dir>/output/analytics-report-<timestamp>.csv
```

Videos without a view count are left out of the view ranking. Videos without an average percentage viewed are left out of the retention ranking. The report does not estimate revenue and does not call a difference statistically significant.

A snapshot looks like this. Null fields were not supplied:

```json
{
  "date": "2026-12-03",
  "recorded_at": "2026-12-03T06:00:00.000Z",
  "views": 1200,
  "engaged_views": null,
  "average_view_duration_seconds": 8.5,
  "average_percentage_viewed": 42.0,
  "viewed_percentage": 61.5,
  "swiped_away_percentage": 38.5,
  "subscribers_gained": null,
  "likes": 40,
  "comments": null,
  "shares": null
}
```

## End-to-end workflow

This is the path exercised by `tests/release_workflow.rs`. It uses synthetic media and does not call an AI service or YouTube.

1. `init` a project. The survival template names scenes `setup`, `attempt`, and `result`.
2. `assets import` each scene video. Name the file `setup.mp4` so it lands on the path already stored in `project.json` (`scenes/setup.mp4`). Pass `--scene` with the scene id.
3. Import the voiceover, music, sound effects, SRT, character image, and thumbnail the same way.
4. Edit `project.json` and set `audio` and `subtitles` to those imported paths. Leave the `scenes` array in the order `init` wrote.
5. `assets verify`, then `validate`, then `inspect`.
6. `render --profile preview` or `--profile production`.
7. `qc` the MP4 in `output/`.
8. `publish prepare` with the title, description, and thumbnail you want to paste into YouTube Studio.
9. After you upload, `publish status --set uploaded`, then `--set published --url` with the video link.
10. `analytics record` the numbers you copy from YouTube Studio. `analytics report` on the folder that contains the project writes JSON and CSV.

`render` refuses to replace an existing MP4. `publish prepare` refuses to replace an existing package unless you pass `--force`, and `--force` does not reset status or analytics. A second analytics record for a new date leaves the earlier snapshot file unchanged.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| `ffmpeg was not found on PATH` or the same message for `ffprobe` | Install FFmpeg, then open a new terminal. `ffmpeg -version` and `ffprobe -version` should both print a version. |
| `project validation failed` and `file not found` right after `init` | The scene paths are placeholders. Import or copy the media, then validate again. |
| `output already exists` | The MP4 was left in place. Remove that file yourself before rendering the same profile again. |
| `publishing package already exists` | Pass `--force` to replace the generated text files. Status and analytics stay. |
| `no font available for subtitles` | Set `subtitles.font_file` to a `.ttf` or `.otf` file. macOS looks for Arial under `/System/Library/Fonts` and `/Library/Fonts`. Windows looks for `C:\Windows\Fonts\arial.ttf`. |
| QC prints `FAIL` | The file was kept. Read the failed checks. The usual ones are resolution other than 1080x1920, a frame rate away from 30, or audio that is not AAC. |
| `a YouTube URL is required when setting status to published` | Pass `--url https://www.youtube.com/...` or `https://youtu.be/...`. |
| `average percentage viewed must be a percentage from 0 to 100` | Enter the Studio number as 0 through 100. Leave the flag off when you do not have that number. |
| Publishing checklist exits 1 | The package was still written. Failed lines are marked `[fail]`. `[manual]` lines are yours to do in YouTube Studio. |

## Release build

From the repository root, after `rustc` and `cargo` are on `PATH`:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

macOS and Linux binary:

```bash
./target/release/shorts-engine --help
./target/release/shorts-engine version
```

Windows binary, from `cmd` or PowerShell in the repository root:

```bat
cargo build --release
.\target\release\shorts-engine.exe --help
.\target\release\shorts-engine.exe version
```

The release build on this repository was run on macOS. The Windows commands above are the equivalent build steps. They were not executed on a Windows machine in this audit.

`cargo test` includes synthetic renders when FFmpeg and FFprobe are on `PATH`. Tests that replace `ffmpeg` with a shell script, and the Ctrl-C batch test, are compiled only on Unix.

## Tests

The commands in [Release build](#release-build) are the ones to run before a release. `cargo test` skips FFmpeg cases when `ffmpeg` or `ffprobe` is missing. Unix-only cases cover a forced FFmpeg failure and Ctrl-C during `batch`.

## Code layout

| Module | Purpose |
| --- | --- |
| `src/main.rs` | CLI. Parses commands and prints results. |
| `src/lib.rs` | Crate root. Connects the modules below. |
| `src/config.rs` | Turns `project.json` into Rust structs with Serde. Checks the JSON shape only. |
| `src/validator.rs` | Checks the project directory, required values, and that every referenced file exists. |
| `src/ffmpeg.rs` | Builds FFmpeg and FFprobe arguments and runs them with `std::process::Command`. |
| `src/subtitles.rs` | Parses SRT cues and draws them into PNG overlays. |
| `src/inspect.rs` | Probes each scene and formats the report. |
| `src/renderer.rs` | Chooses the profile, scene order, mix, subtitles, temp files, and final output path. |
| `src/batch.rs` | Finds nested projects, runs them with a worker pool, and writes the batch report. |
| `src/qc.rs` | Checks a finished MP4 with FFprobe. |
| `src/scaffold.rs` | Creates a project directory from a template. |
| `src/manifest.rs` | Loads and saves `manifest.json`. |
| `src/assets.rs` | Imports files, lists them, probes them, and checks the catalog. |
| `src/sha256.rs` | Hashes files to find duplicates. |
| `src/publish.rs` | Writes the local publishing package and the manual status file. |
| `src/analytics.rs` | Appends YouTube Studio snapshots and writes JSON and CSV reports. |
| `src/imageinfo.rs` | Reads PNG, JPEG, and WebP dimensions without changing the file. |

`ffmpeg.rs` does not decide which scenes exist or where the finished file goes. `renderer.rs` does not assemble raw process calls inline; it asks `ffmpeg.rs` for the argument list and then runs it.

## What this build does not do

- Call Higgsfield or any other external AI API
- Download or generate video, audio, or images
- Recognize faces or detect characters in a frame
- Reorder scenes in `project.json`
- Upload, schedule, or authenticate a video with YouTube
- Call the YouTube Data API or control a browser
- Generate a thumbnail, title, or description
- Fill in a metric you did not supply, or estimate revenue
- Judge visual quality, intelligibility, or audio clipping
- Generate narration, music, or subtitles
- Edit ASS/SSA subtitles or style each cue separately
- Replace an output file that already exists
- Use a hardware encoder (`libx264` only)
- Treat `manifest.json` as the render contract. Scene order, volumes, and subtitles stay in `project.json`
- Mark a video uploaded or published unless you set that status

Subtitle burn-in draws each SRT cue to a transparent PNG and overlays it. It does not use FFmpeg's `subtitles` filter, because that filter needs libass and the Homebrew FFmpeg 9 formula used here is built without it. A glyph the selected font does not contain is left blank. Set `subtitles.font_file` when the system font cannot draw the language you need. The outline is black. Lines that are wider than the frame are drawn smaller so they fit.

CSV reports are UTF-8 without a byte-order mark. Paths stored in JSON use `/`. SHA-256 duplicate checks use a pure Rust implementation of FIPS 180-4. The known test vectors passed on macOS. This audit ran on macOS (Darwin). Windows path, rename, font, signal, and process behavior is implemented with the Rust standard library and has not been executed on Windows here.

## License

No license is set yet.
