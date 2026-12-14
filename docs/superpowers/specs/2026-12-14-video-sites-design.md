# Video sites through yt-dlp: design

Date: 2026-12-14. Status: proposed, waiting for approval.

## Intent

Ferrofetch should be able to fetch what a video page offers: the video, the audio
alone, subtitles, the thumbnail and the description, for single videos and for whole
playlists. The developer must not carry the legal and maintenance weight of a site
extractor, so the feature is an optional extra the user switches on, and the work of
talking to video sites is done by yt-dlp, a separate program the user adds.

## Goals

- A link to a video page or playlist, added like any other link, shows up in the Link
  Grabber as a package with one entry per thing that can be fetched.
- The user picks what to fetch there, with the tools the Link Grabber already has.
- Downloads appear in the normal list with progress, speed, pause, stop and resume.
- The feature is off until the user switches it on and yt-dlp is present.

## Non-goals (this version)

- Sign-in, cookies, private or age-restricted videos, live streams.
- Fetching ffmpeg for the user. Without ffmpeg, qualities that need merging are not
  offered.
- Automatic updates of yt-dlp. There is a button to check and update.

## Anti-goals

- No site-specific extraction code in the repository, and no copy of yt-dlp or ffmpeg
  in the repository or the installers.
- The README and the app describe "video sites through yt-dlp", not a named site, and
  show no links to copyrighted material.
- Nothing runs yt-dlp unless the user switched the feature on.

## Approaches

1. **yt-dlp as an external program (chosen by the user on 2026-12-14).** A plugin on
   the existing host-plugin seam asks yt-dlp what a page offers and lets yt-dlp do the
   download. Follows site changes by updating one file; covers many sites; keeps site
   code out of the project. Costs: a new kind of transfer in the engine (a tool does
   the download, not the engine's own HTTP code), and behaviour depends on a program
   the project does not control.
2. **An own extractor in Rust.** No external program, but breaks every few weeks when
   a site changes, and puts exactly the risky code into the repository.
3. **A Rust library that extracts.** Same risk as 2 with less control; the available
   crates lag behind site changes.

## How it works

### Finding out what a page offers

- The plugin `tool_media` handles a link when the feature is on and the link's host is
  on the user's list of video hosts (Settings, see below).
- Crawl: `yt-dlp --dump-single-json --flat-playlist -- <url>`, run without a shell,
  with a time limit. A playlist becomes one package named after the playlist; each
  video contributes entries. A single video becomes one package named after the video.
- For each video the plugin returns one link per wanted part, marked in the link's
  fragment so each stays an ordinary link in lists and storage:
  `…#ferrofetch-part=video`, `audio`, `subtitles:<lang>`, `thumbnail`, `description`.
  Which parts are produced by default is a setting; the user removes what they do not
  want in the Link Grabber. File types "Video", "Audio", "Subtitles" join the quick
  filters.
- Check: name and, where yt-dlp reports it, size; "online" when yt-dlp can read the
  page.

### Downloading

- The plugin seam gains one answer besides Ready, Wait and Ask:
  `Resolved::Tool(ToolJob)`: a program path, arguments, the folder and the file name to
  produce. The engine runs it as the link's transfer in place of its own HTTP code.
- The engine starts the program without a shell, with the URL after `--`, output
  confined to the package folder, and reads progress lines yt-dlp prints
  (`--newline --progress-template`) to report bytes, total and speed.
- Stop or pause ends the process (and its children); resume starts it again and yt-dlp
  continues its partial file. Removing a link deletes the partial files.
- The global speed limit is passed as `--limit-rate`, divided among running tool jobs;
  the engine's own limiter does not apply to them. Slots (downloads at once, per host)
  count tool jobs like any other download. Connections per file and checksums do not
  apply.
- Quality: a setting (best, up to 1080p, up to 720p) turned into yt-dlp's format
  selection. Qualities that need merging are used only when ffmpeg is configured.
- Description and thumbnail are fetched with yt-dlp's own options for them, skipping
  the media.

### Getting yt-dlp

Settings gets a page "Video sites":

- a switch "Use yt-dlp for video sites" (off);
- where yt-dlp is: found on the PATH, or a file the user picks, or a button "Get
  yt-dlp" that downloads the official release file from yt-dlp's GitHub releases into
  the app's data folder after the user confirms, and checks it against the SHA-256 sums
  published with that release; "Check for update" does the same later;
- where ffmpeg is: found on the PATH or a file the user picks (optional);
- the list of video hosts the plugin handles;
- default quality, default parts, subtitle languages.

The page says in one sentence that yt-dlp is a separate program with its own licence
and that the user is responsible for what they download.

## Constraints

- Programs are started only from a path the user chose or that the app downloaded and
  verified; never from the current folder; arguments are passed as a list.
- No blocking work on the engine's actor: running the tool and reading its output
  happen off it, like transfers and extraction.
- Windows, Linux and macOS: the same code; the release file name differs per platform.
- English and German texts for everything new.

## Left to the builder

Exact progress template and parsing; process-tree termination per platform; how tool
jobs share the speed limit; file naming and collisions; error texts from yt-dlp's exit
codes and messages.

## Open decision for the user

Whether the list of video hosts ships empty (the user types the hosts they want) or
pre-filled with a few well-known video hosts. Recommended: pre-filled, because an
empty list makes the feature look broken; it is a list of host names, not site code.
