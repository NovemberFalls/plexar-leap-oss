# Plexar Leap

Tell your computer what you want done, and Leap does it: it opens apps, moves and sizes windows, clicks and types. It is a
small glass bar on your screen.

![Paint with a chessboard that Leap drew, and the Leap bar](docs/images/leap.png)

> Early version, for Windows 10 and 11, and [Linux with X11](#linux). Leap does what you ask at once: read [Safety](#safety).

1. Get the [installer](https://leap.plexar.tech/PlexarLeapSetup.exe) and run it. It is not code-signed yet, so Windows
   may ask: More info, then Run anyway.
2. Read how it works, choose who plans (Leap checks a key before it keeps it), and agree to who receives your screen.
3. Hold right Ctrl, say what you want, and let go: "open Notepad on the left half and write a shopping list".

It is a thin bar at the top of the screen; drag it anywhere. **Always listen** keeps the microphone open instead. Say
"Leap" to start a conversation, then just talk: "open Chrome", "put it on the left". Say "Leap" again, or "stop
listening", to pause; the microphone button is filled while Leap listens to you. Paused, everything you say without the
name is dropped, on your computer. In a conversation Leap takes all speech it hears as meant for it, also from a TV.

With Always listen on, Leap starts on "open Chrome and then ..." while you still talk. Only opening, finding and placing
things starts early; the rest waits until you are done. With Plexar as planner it splits what you say into steps and starts each as soon as you go on to the next.

Leap remembers the last twelve steps, so "it" and "again" work. What you say while it works is done next. It does what
you asked and stops, and does nothing when the request is unclear. You see the pointer
move to a place before Leap clicks there. The Stop button or Esc twice stops it (or saying "stop", with Always listen).
So does using the mouse or keyboard while Leap is in the middle of a step.

Short commands such as "open Chrome", "put it on the left", "scroll down" or "undo" run at once, without a model
(`clients/leap/src/quick.rs`). If one fails, the planner takes over.

## Connect your AI

Choose one in the first-run setup, or later in Settings. One is enough.

| You have | Do this | It costs |
|---|---|---|
| A paid Claude plan | Install [Claude Code](https://claude.com/claude-code), run `claude auth login` in a terminal, pick Claude in Leap | Your plan's normal limits; no key |
| A ChatGPT plan with Codex | `npm i -g @openai/codex`, then `codex login`, pick ChatGPT in Leap | Your plan's normal limits; no key |
| An OpenAI, Anthropic or Plexar key | Pick it in Leap and paste the key | OpenAI and Anthropic bill you for each step; Plexar does not |

Leap says what is missing when you press Save. It keeps a key in Windows Credential Manager; you need no other vault.

## When it gets something wrong

Say "log error" and what went wrong ("Leap, log error" while it is paused). Leap writes the last request to
`~/.plexar-leap/errors`: what it heard, what the planner was told and answered, and the last screenshot. That can hold
anything that was on the screen or typed. It is never sent anywhere; delete it when you like. Settings, Logged errors
opens the folder.

## Updates

Leap looks for a new version when it starts and every hour at `leap.plexar.tech`, and installs it when it is not in use.
It installs only files signed with the release key.

## Apps it does not know

Leap finds any app in the Start menu by name and reads its buttons and fields through Windows' accessibility interface,
so most apps need nothing. When a name was misheard, it looks for similar ones. For an unusual app, write a note:
Settings, App notes opens `~/.plexar-leap/apps`. The text in `NAME.md`, where NAME is the program's file name without
`.exe`, goes to the planner while that app is in front. Leap comes with notes for Plexar Studio, Remote and Harness.

Games, remote desktops and apps that draw their own controls work from the picture only, and less well. If you make an
app: give every button a unique accessible name, use real buttons, expose their state, and offer shortcuts.

## Questions with numbers

"Show me QQQ and where it is trending", "how tall were men and women in the US over the years", "chart this table": Leap
gets the numbers, does the sums itself and shows a chart beside what you are reading. Prices come from Yahoo Finance,
which can stop offering them; public statistics from [Our World in Data](https://ourworldindata.org). Other numbers come from the page on your screen.
A chart says so when the model read its numbers from the picture. Nothing in it is advice to buy or sell.

## Linux

For Ubuntu 22.04 to 24.04 and Debian 12 and 13, on a 64-bit Intel or AMD processor, with 4 GB of free memory:

1. Log out. At the login screen, click the gear and choose "Ubuntu on Xorg" or "GNOME on Xorg". Leap does not work on Wayland yet.
   Ubuntu 25.10 and later have no such choice in their standard desktop; Xfce and other X11 desktops work there.
2. Get the [package](https://leap.plexar.tech/PlexarLeap.deb) and install it: `sudo apt install ./PlexarLeap*.deb`.
3. Start Plexar Leap from your apps and follow its steps.

New versions come with the updates of your system, and Ubuntu and Debian install them by themselves where automatic updates are on. Restart
Leap to use the new one. To turn this off, write `Enabled: no` in `/etc/apt/sources.list.d/plexar-leap.sources`. Not there yet: coding agents, "Follow only me", and answers aloud on most
systems. Let Leap open Chrome or Chromium itself: one that was open already does not show it the buttons on a page.
It was tested on virtual screens; tell us how it does on yours.

## Live subtitles

"Translate this video", "translate what they are saying", "give me live subtitles in Spanish": Leap listens to what your
computer plays, a video or a call, and shows subtitles at the bottom of the screen, a few seconds behind the speaker. Say
"stop translating" or close them to end it. Speech becomes text on your computer, in 14 languages: English, French, German,
Italian, Spanish, Portuguese, Greek, Dutch, Polish, Chinese, Japanese, Korean, Vietnamese and Arabic. Only that text goes to
the model that plans for you. It needs Plexar, an OpenAI key or an Anthropic key; with a key, every line is billed to it.
Ask people in a call before you do this: in some places that is the law.

## Games of reflexes and memory

Open a game such as the aim trainer, reaction time, sequence memory or visual memory test and say "play this" or "get to level 20". The model only says which game it is and where it starts. Leap then watches the game's panel itself, many times a second, and clicks without asking a model.

It clicks only inside that panel and stops when another window comes to the front, when you move the mouse, or with Esc twice. Do not use it where a program that plays for you is against the rules.

## Voice

English only. The first start downloads a 2.4 GB speech model (Cohere Transcribe 2, Apache-2.0), pinned and checked. After
that, speech becomes text on your computer: no sound is saved or sent. It uses the graphics card, about 2.4 GB of its
memory while Leap is open, or the processor when there is none. A 4-second command took under 0.1 s on an RTX 3090,
0.2 s on a GTX 1070 and about 0.8 s on the processor. The first start on a graphics card takes some seconds longer.

Answers are read aloud by a voice you choose in the first setup or in Settings: 28 English voices of
[Kokoro](https://huggingface.co/hexgrad/Kokoro-82M) (Apache-2.0, a download of 340 MB), made on your computer, or the voice of Windows. You can turn it off. Leap does not listen while it talks:
hold right Ctrl to interrupt it. "Volume up", "mute", "pause the music" and "next song" work at once, without a model.
So does "remind me in ten minutes to call Sam": Windows shows the reminder, even when Leap is closed.

In Settings, Answers: read them aloud, only show them, or ask first. Leap does not talk after a command that worked. While an answer is shown, "close" closes the answer and not your app, and "read it aloud" reads it. To silence Leap, click Silence or press right Ctrl: it does not listen while it talks.

With Always listen on, Leap can follow only you: Settings, Follow only me, and read three sentences. It keeps 256 numbers
that describe your voice, on your computer. This keeps the television and other people out. It is no lock: a recording of
you passes, and so does anything shorter than 0.8 s. Anyone can say "stop", and holding the key works for everyone.

## Writing

Say the words ("type hello Sam, are you coming") or what to write ("write a reply that I will be late"). It sends only
when you say so. In Parsec, Plexar Remote and other remote desktops Leap types with real key presses; both computers need the same
keyboard layout, with Caps Lock off.

## Who plans, and who pays

| Planner | Uses | Billed per use |
|---|---|---|
| `claude` (default), `claude:opus`, ... | your Claude plan, through the Claude Code CLI you signed in to | no |
| `chatgpt`, `chatgpt:MODEL` | your ChatGPT plan, through the Codex CLI you signed in to | no |
| `plexar`, `plexar:MODEL` | Plexar, your Plexar key | no |
| `openai`, `openai:MODEL` | OpenAI, your OpenAI key; `gpt-6-luna` unless you name one | **yes, to you** |
| `anthropic`, `anthropic:MODEL` | Anthropic, your Anthropic key; Haiku unless you name one | **yes, to you** |
| `api:MODEL` | another OpenAI-compatible server: `LEAP_API_URL`, `LEAP_API_KEY` | **by that server** |
| `demo` | nothing; scripted | no |

Pick one in the app's settings. A key you type there is kept in Windows Credential Manager. `PLEXAR_API_KEY`,
`OPENAI_API_KEY` or `ANTHROPIC_API_KEY` in the environment is used first. A key is used only when you pick its planner.

With `claude` and `chatgpt`, Leap removes API key variables before it starts the CLI and stops if the CLI reports an
API key as its sign-in, or (Claude) that the plan has run out and extra usage would be billed. It never sees your
sign-in. The CLIs run without tools: they can only write text.

`LEAP_PLEXAR_URL` changes the Plexar address. `LEAP_COORDS=norm1000` is for models that answer on a 0-1000 grid.

## Safety

- The first run names who receives the screen and waits for your yes. Leap sees the whole display the front window is
  on; password manager windows and Leap itself are black in every picture, and password fields are never read.
- For a question about a page or document, Leap also sends its text (up to 20,000 characters), including what is scrolled
  out of sight.
- Longer text goes into Word, PowerPoint, Notepad, WordPad and OneNote through the clipboard. What was on it is put back.
- "Build me a ..." or "make a case for my phone" goes to a coding agent on your computer: Codex, Claude Code or Plexar Harness
  (choose in Settings). It gets the request, not the screen, and works without asking in a new folder in `Documents\Leap`.
  Windows keeps it from changing files elsewhere, except for its own temporary files; it can read your files and use the
  internet. "Stop" ends it. Without an agent, Leap offers to install Plexar Harness, and does so only when you click Install.
- What you ask for, the app does at once: "send it" sends. Before it sends, deletes, pays, runs or closes something your own words did not ask for, it shows you the step and waits
  for your "yes", spoken or clicked. This goes by the names of buttons, by known keys and by English words, so it can miss
  something: a button without a name, a file that is dragged, a short web address. With Always
  listen, a spoken "yes" counts only while you hold right Ctrl; anybody can say no. Stop it with the Stop button or Esc
  twice. The planner is told to send, delete, buy or submit only what you asked for; that is an instruction to a model,
  not a lock. Dangerous shell text is always refused.
- `leap` in a terminal still asks before those steps and before clicking something with no name.
- It opens only apps from the Start menu's list, by name: no paths, links or arguments.

## In a terminal

`leap` is the same engine for scripts. It acts by default; `--mode dry-run` only shows the steps, and
`--app NAME --mode background` works in one app while you keep working. `leap --help` lists the rest.

## Build and test

You need Windows and Rust. The interface is plain HTML; Node is only for the Tauri command.

```
cd clients
cargo test --workspace                               # one test measures time: run it on a quiet computer
cargo test -p plexar-leap --test live -- --ignored   # takes the mouse: moves and types in Character Map
cd app
powershell -File fetch-transcribe.ps1                # the speech engine, once; pinned and checked
node fetch-voice.mjs                                 # what runs its voice, once; the same
npx @tauri-apps/cli@2 build                          # the installer
```

A build of your own still takes updates from `leap.plexar.tech`; change `plugins.updater` in `tauri.conf.json` for a
fork. For Linux, `clients/app/fetch-transcribe.sh` and `node clients/app/fetch-voice.mjs` get the speech engines, and `npx @tauri-apps/cli@2 build` makes the
package; build it on Debian 12 or Ubuntu 22.04.

| Folder | What it is |
|---|---|
| `clients/app` | the bar (Tauri), voice, settings, updates |
| `clients/leap` | the engine: planners, prompt, instant commands, apps and windows, notes |
| `clients/windows`, `clients/linux` | screen capture, accessibility, mouse and keyboard |
| `clients/core`, `clients/protocol`, `clients/brain` | session, safety rules, the command lines and their parser |

## Credits

Leap is a fork of [Freefall](https://github.com/walidboulanouar/freefall) by Walid Boulanouar and contributors.
`clients/app` and `clients/leap` are new; the other crates are Freefall's, renamed and changed. Speech uses
[transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT) and Cohere Transcribe 2 (Apache-2.0). Voices are told apart by
[WeSpeaker](https://github.com/wenet-e2e/wespeaker)'s ResNet34 model, trained on VoxCeleb (CC BY 4.0), an idea from
[OpenUltron](https://github.com/codeWithNitish01/OpenUltron).

MIT licence, see [LICENSE](LICENSE). Not made or endorsed by Anthropic, OpenAI or Microsoft.
