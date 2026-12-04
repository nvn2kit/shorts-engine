# Production guide: the-locked-door

Roblox-style horror Short. Three scenes from the horror template: hook, clue, reveal. The player finds a door that was not in the lobby, a name scratched on the wall, and the door opening onto the same lobby.

Run every command from the repository root. The binary is `./target/release/shorts-engine`. On Windows the binary is `.\target\release\shorts-engine.exe`. This project was prepared on macOS. Windows was not part of the release audit.

`project.json` is already the render contract. Import fills `manifest.json` and copies files. It does not edit `project.json`.

## 1. Put masters outside this directory

Create a folder that is not inside `productions/the-locked-door`. Name each file exactly as `ASSET-CHECKLIST.md` lists. Example layout:

```text
~/shorts-incoming/the-locked-door/
  hook.mp4
  clue.mp4
  reveal.mp4
  voiceover.wav
  music.wav
  sfx-creak.wav
  sfx-whisper.wav
  sfx-sting.wav
  captions.srt
  keeper.png
  cover.png
```

A source file inside this project is registered at its current path. It is not copied into `scenes/`, `audio/`, `subtitles/`, `characters/`, or `thumbnails/`.

## 2. Import assets

```bash
shorts-engine assets import productions/the-locked-door \
  --type scene_video --file ~/shorts-incoming/the-locked-door/hook.mp4 --scene hook

shorts-engine assets import productions/the-locked-door \
  --type scene_video --file ~/shorts-incoming/the-locked-door/clue.mp4 --scene clue

shorts-engine assets import productions/the-locked-door \
  --type scene_video --file ~/shorts-incoming/the-locked-door/reveal.mp4 --scene reveal

shorts-engine assets import productions/the-locked-door \
  --type voiceover --file ~/shorts-incoming/the-locked-door/voiceover.wav

shorts-engine assets import productions/the-locked-door \
  --type background_music --file ~/shorts-incoming/the-locked-door/music.wav

shorts-engine assets import productions/the-locked-door \
  --type sound_effect --file ~/shorts-incoming/the-locked-door/sfx-creak.wav

shorts-engine assets import productions/the-locked-door \
  --type sound_effect --file ~/shorts-incoming/the-locked-door/sfx-whisper.wav

shorts-engine assets import productions/the-locked-door \
  --type sound_effect --file ~/shorts-incoming/the-locked-door/sfx-sting.wav

shorts-engine assets import productions/the-locked-door \
  --type subtitle --file ~/shorts-incoming/the-locked-door/captions.srt

shorts-engine characters add productions/the-locked-door \
  --id keeper --name Keeper --image ~/shorts-incoming/the-locked-door/keeper.png

shorts-engine assets import productions/the-locked-door \
  --type thumbnail --file ~/shorts-incoming/the-locked-door/cover.png --id cover
```

Those commands land on the paths already stored in `project.json`:

| Source filename | Destination |
| --- | --- |
| `hook.mp4` | `scenes/hook.mp4` |
| `clue.mp4` | `scenes/clue.mp4` |
| `reveal.mp4` | `scenes/reveal.mp4` |
| `voiceover.wav` | `audio/voiceover.wav` |
| `music.wav` | `audio/music.wav` |
| `sfx-creak.wav` | `audio/sfx-creak.wav` |
| `sfx-whisper.wav` | `audio/sfx-whisper.wav` |
| `sfx-sting.wav` | `audio/sfx-sting.wav` |
| `captions.srt` | `subtitles/captions.srt` |
| `keeper.png` | `characters/keeper.png` |
| `cover.png` | `thumbnails/cover.png` |

A second import of the same destination fails and leaves the first file in place.

## 3. Verify, validate, and inspect

```bash
shorts-engine assets verify productions/the-locked-door
shorts-engine assets inspect productions/the-locked-door
shorts-engine scenes productions/the-locked-door
shorts-engine validate productions/the-locked-door
shorts-engine inspect productions/the-locked-door
```

`validate` checks that every path in `project.json` exists. `inspect` prints each scene's resolution, duration, frame rate, and codec. Add those three durations. Move `start_ms` and the SRT cues onto the real timeline before rendering. The numbers in `project.json` are the 15 second plan from the checklist.

## 4. Render preview and run QC

```bash
shorts-engine render productions/the-locked-door --profile preview
shorts-engine qc productions/the-locked-door/output/the-locked-door-preview.mp4
```

Preview is 1080x1920, 30 fps, H.264, AAC, about 4 Mbps video and 128 kbps audio. `qc` prints `PASS` when the file matches that contract. Watch the preview and confirm the creak, whisper, and sting sit on the right frames.

## 5. Render production

```bash
shorts-engine render productions/the-locked-door --profile production
shorts-engine qc productions/the-locked-door/output/the-locked-door-production.mp4
```

Production uses the same frame size at about 12 Mbps video and 192 kbps audio. If either MP4 already exists, delete that file yourself before rendering the same profile again. The engine will not replace it.

## 6. Prepare YouTube metadata

This writes files under `output/publishing/`. It does not upload.

```bash
shorts-engine publish prepare productions/the-locked-door \
  --title "The door that was not there" \
  --description "A Roblox horror short. A door appears in the lobby, the wall has your name, and the door opens onto the same room." \
  --category horror \
  --language en \
  --thumbnail cover \
  --tag roblox \
  --tag horror \
  --hashtag roblox \
  --hashtag horror
```

Copy `output/publishing/title.txt`, `description.txt`, and `tags.txt` into YouTube Studio with `output/the-locked-door-production.mp4` and `thumbnails/cover.png`. Set the audience in Studio. The checklist marks that upload as `[manual]`.

After the video is on YouTube, record the status yourself:

```bash
shorts-engine publish status productions/the-locked-door --set uploaded
shorts-engine publish status productions/the-locked-door --set published \
  --url https://www.youtube.com/shorts/VIDEO_ID
```

## Before the first real render

Resolve these before `render --profile preview`:

1. Every row in `ASSET-CHECKLIST.md` is still missing. `validate` cannot pass until those eleven files exist at the listed paths.
2. Source files have to use those exact filenames and have to live outside this project directory. Any other name is copied to a path `project.json` does not reference.
3. The effect times and the SRT example assume hook 4 s, clue 5 s, and reveal 6 s. `inspect` will show the real lengths. Update `start_ms` and the cue times to that cut.
4. Write `captions.srt` from the recorded English voiceover. The sample cues in the checklist are a timing sketch, not a file in `subtitles/`.
5. Scene clips need their own picture and should not already contain the finished voice, music, or effects. Those tracks are mixed on top of the scene audio.
6. Supply a 1280x720, 16:9 thumbnail under 2 MB. The engine does not create one.
7. The Keeper image is only a catalog entry. It will not appear in the video unless it is already inside a scene clip.
8. If burn-in reports that no font is available, add `subtitles.font_file` pointing at a `.ttf` or `.otf` that can draw the cue text.
9. Render preview and read the QC result before the production encode. Neither output file exists yet, so the first render of each profile is free to write. A later render of the same profile is refused.
10. Upload stays in YouTube Studio. `publish prepare` only writes the local package.
