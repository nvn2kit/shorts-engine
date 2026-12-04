# Asset checklist: the-locked-door

Horror & Mystery template. `init` created the scene ids `hook`, `clue`, and `reveal` and the paths below. Import copies a file from outside this directory into `{folder}/{source filename}`. The source filename is the destination filename. A file already inside this directory is registered where it already sits and is not moved.

Keep masters in a folder outside `productions/the-locked-door`, named exactly as in the Source filename column. None of these files are in the project yet.

| Role | project.json path | Source filename | Import type | Scene id | Status |
| --- | --- | --- | --- | --- | --- |
| Hook scene | `scenes/hook.mp4` | `hook.mp4` | `scene_video` | `hook` | Missing |
| Clue scene | `scenes/clue.mp4` | `clue.mp4` | `scene_video` | `clue` | Missing |
| Reveal scene | `scenes/reveal.mp4` | `reveal.mp4` | `scene_video` | `reveal` | Missing |
| Voiceover | `audio/voiceover.wav` | `voiceover.wav` | `voiceover` | | Missing |
| Background music | `audio/music.wav` | `music.wav` | `background_music` | | Missing |
| Door creak, 1200 ms | `audio/sfx-creak.wav` | `sfx-creak.wav` | `sound_effect` | | Missing |
| Whisper, 5400 ms | `audio/sfx-whisper.wav` | `sfx-whisper.wav` | `sound_effect` | | Missing |
| Sting, 9600 ms | `audio/sfx-sting.wav` | `sfx-sting.wav` | `sound_effect` | | Missing |
| English subtitles | `subtitles/captions.srt` | `captions.srt` | `subtitle` | | Missing |
| Character reference | `characters/keeper.png` | `keeper.png` | `characters add` | | Missing |
| Thumbnail | `thumbnails/cover.png` | `cover.png` | `thumbnail` | | Missing |

Scene order in `project.json` is hook, then clue, then reveal. That order is the edit. Import does not change it.

## What each file needs to be

Scene videos: `.mp4`, `.mov`, `.mkv`, or `.webm`, each with a video stream. The renderer scales them to 1080x1920 at 30 fps. Deliver them without a finished voice, music bed, or sound-effect track. Scene audio is kept and mixed under the files in `audio`.

Voiceover, music, and effects: `.wav`, `.mp3`, `.m4a`, `.aac`, `.flac`, or `.ogg`. The names above use `.wav`. If a master has another supported extension, change the matching `project.json` path to that extension before import, and name the source file the same way.

English SRT: UTF-8 `.srt`. Write the cues from the recorded voiceover. One planned shape, with times you will replace after `inspect`:

```text
1
00:00:00,400 --> 00:00:03,800
That door was not here yesterday.

2
00:00:05,400 --> 00:00:08,600
The name on the wall is mine.

3
00:00:09,600 --> 00:00:13,500
It opens onto the same lobby.
```

Character image: `.png`, `.jpg`, `.jpeg`, or `.webp`. The catalog stores it. The renderer does not place it in the frame.

Thumbnail: `.png`, `.jpg`, `.jpeg`, or `.webp`. Use 1280x720, 16:9, and keep the file under 2 MB. The checklist warns below 1280x720 and treats a file under 640x360, far from 16:9, or over 2 MB as unsuitable. The engine does not draw this image.

## Planned timestamps

These times assume a 15 second cut: hook 0–4 s, clue 4–9 s, reveal 9–15 s. They are planning numbers. Replace them after `inspect` prints the real duration of each scene.

| Track | Start | Gain |
| --- | --- | --- |
| Voiceover | 400 ms | 1.0 |
| Music | 0 ms, fade in 500 ms, fade out 800 ms | 0.2 |
| `sfx-creak.wav` | 1200 ms, during hook | 0.9 |
| `sfx-whisper.wav` | 5400 ms, during clue | 0.7 |
| `sfx-sting.wav` | 9600 ms, at the reveal | 0.85 |
