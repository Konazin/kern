# Kern

A coding agent for small local models on weak computers, written in Rust. The target is a computer with 8 GB of RAM and no graphics card. It reads the project, edits files, runs tests and uses git, always with permissions decided by the code and not by the model.

- **Light.** One 9 MB file, without Node or Python. It used 6 MB of RAM in the tests, not counting the model.
- **Short prompt.** Instructions and tools add up to about 800 tokens. Skills and MCP only spend prompt when they are on, and even then only their names go in.
- **Held to the project.** On Linux, approved commands run in a sandbox: they only change the project, do not see your passwords and have no internet until you allow it.
- **Everything on your computer.** Kern talks to the `llama-server` on your machine, or to the model server that you choose. It only uses the internet when you ask it to download a model or to update, or if you turn on the web search.

It works with real models on Linux. On Windows it passes the automatic tests, but nobody has used it day to day yet, and there is no sandbox there. The interface speaks English, Portuguese and Spanish.

## Install

Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/Konazin/kern/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/Konazin/kern/main/install.ps1 | iex
```

Both download the latest version, check its SHA-256 and install it only for your user. After that, `kern update` updates it. Kern never looks for versions by itself.

You also need `llama-server`, from [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), and, on Linux, the `bubblewrap` package for the sandbox. Kern downloads the model for you.

## Compared with other agents

On December 24, 2026, Kern faced [Pi](https://github.com/earendil-works/pi) 1.11.0 and [little-coder](https://github.com/itayinbarr/little-coder) 1.20.0 in 11 coding tasks, all with the same model, a 4B Qwen3.5. It tied in tasks solved and spent less time, tokens and memory.

| | Kern, 8K | Pi, 8K | Kern, 16K | little-coder, 16K |
| --- | --- | --- | --- | --- |
| Solved | 48 of 55 | 47 of 55 | 17 of 22 | 17 of 22 |
| Median time per task | 7.9 s | 11.4 s | 8.5 s | 17.2 s |
| Tokens read in total | 112K | 150K | 41K | 95K |
| Memory, without the model | 6 MB | 106 MB | 6 MB | 301 MB |

"8K" and "16K" are the size of the context, in tokens. little-coder only appears with 16K because its prompt fills the 8K window.

**What this does not prove.** The 11 tasks were chosen by whoever made Kern, and Kern had already been tuned with them, with a single model. Everything ran with a graphics card. A difference of one or two tasks is luck. And there is one task where Kern loses badly: fixing two bugs in different modules, 2 of 5 against 5 of 5 for Pi.

<details>
<summary>Results per task, 8K context</summary>

| Task | Kern | Pi | Kern's time | Pi's time |
| --- | --- | --- | --- | --- |
| Two bugs in different modules | 2 of 5 | 5 of 5 | 39.2 s | 36.0 s |
| Rename a class in 5 files | 3 of 5 | 4 of 5 | 17.1 s | 23.4 s |
| Find the cause in a dependency | 4 of 5 | 4 of 5 | 19.4 s | 21.8 s |
| Find a change in git | 4 of 5 | 3 of 5 | 1.4 s | 4.7 s |
| Extract a function to another module | 5 of 5 | 3 of 5 | 11.9 s | 22.7 s |
| Answer about several files | 5 of 5 | 3 of 5 | 5.1 s | 11.3 s |
| Create a function with a test | 5 of 5 | 5 of 5 | 10.3 s | 14.7 s |
| Run the tests and fix | 5 of 5 | 5 of 5 | 7.8 s | 11.3 s |
| Edit the middle of a long file | 5 of 5 | 5 of 5 | 7.7 s | 7.1 s |
| Tell the state of git | 5 of 5 | 5 of 5 | 3.1 s | 3.5 s |
| Commit a single file | 5 of 5 | 5 of 5 | 1.6 s | 2.6 s |

The time is the median of the 5 attempts.

</details>

**How it was done**

- Model Qwen3.5-4B-Heretic in Q4_K_M, on llama.cpp with Vulkan, on an 8 GB RX 5700 limited to 110 W.
- The agents took turns on the same task, with the same request, each attempt in a new project and inside a sandbox (bubblewrap). There were 5 repetitions against Pi and 2 against little-coder.
- A checker verified the result of each task, and a task only counts as solved if the agent also ended properly.
- Pi ran with settings adjusted for a small window. It takes 4,096 tokens off the reply, and without the adjustment there would be almost no room left.
- Each attempt waited for the card to cool down, outside the measured time.
- Memory is the summed peak of all processes of the agent (PSS), without `llama-server`. The highest peak was 15 MB for Kern, 169 MB for Pi and 328 MB for little-coder; the table shows the median.
- The server's cache was not cleared between attempts, and the tokens read do not count what was already in it. On a first use, with an empty cache, a large prompt costs more than the table shows.

To repeat it on Linux, with bubblewrap installed:

```bash
GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM=1 llama-server -m model.gguf --port 8080 -c 8192 -np 1 --jinja \
  --device Vulkan0 -ngl 99 --cache-ram 1024 --metrics --slots --chat-template-kwargs '{"enable_thinking":false}'

npm install --prefix FOLDER --ignore-scripts @earendil-works/pi-coding-agent@1.11.0 little-coder@1.20.0
python3 bench/duel.py --tools FOLDER --label duel --agents kern pi --repetitions 5
```

## Without a graphics card

The same 11 tasks, with the processor only: 4 virtual cores of a 2.1 GHz Xeon, with `llama-server` held to 5 GB of RAM, which is what is left for it on an 8 GB computer. 8K tokens of context.

| | Qwen3.5 4B | 4B with MCP on | Qwen3.5 2B |
| --- | --- | --- | --- |
| Solved | 19 of 22 | 9 of 11 | 3 of 11 |
| Median time per task | 1 min 40 s | 1 min 19 s | 2 min 14 s |
| Reading the prompt | 55 tokens/s | | 169 tokens/s |
| Writing | 6 tokens/s | | 12 tokens/s |
| RAM that the server does not give back | 3.6 GB | | 1.8 GB |

The 4B gets there, without hurry: a commit takes 20 seconds, and fixing two bugs in different modules takes 4 minutes. The 2B only got questions about git and one small edit right; in the others it went in circles. The MCP column uses three servers with more than 100 tools in total, which the tasks did not need: they hurt neither the results nor the time.

Only Kern was measured here, without the rivals, and on a virtual server: a real computer, with other memory and an open browser, may be slower. With one or two attempts per task, the results give an idea and not a rate. One of the two rounds of the 4B was before the last adjustment in Kern.

Without a limit, `llama-server` reached 11 GB of RAM in 13 minutes with the 4B, because it keeps copies of the conversation to avoid reading it again. Kern puts a ceiling on those copies. If you open the server yourself on a weak computer, use `--cache-ram 0 --ctx-checkpoints 8 --checkpoint-min-step 256`.

## Use

`kern demo` opens the interface on a made-up project, with ready answers and no model.

With a `llama-server` already open at `127.0.0.1:8080`:

```bash
kern status                                    # is the model ready?
kern                                           # opens the interface in this folder
kern run -m "what does this project do?"       # only reads
kern run --write --commands auto -m "fix the failing test"
kern run -c -m "now write a test for it"       # goes on with the latest conversation
kern undo                                      # undoes the latest request
```

Without `--write`, nothing changes in the project. `--commands auto` approves only commands that read the project or run its tests; with `--write` and the sandbox, also the project's own code and `python -c`. `--allow-command` and `--allow-tool` approve a command or an MCP tool by name. `-c` goes on with the latest conversation of the project, or starts one, and keeps it, so it also shows up in the interface; without it, `kern run` remembers nothing. Close that conversation in the interface before, or the last one to answer is the one that stays. `kern run --help` lists the rest, and `--json` replaces the output with an object for scripts.

In the interface, `/` shows the commands, `Ctrl+R` opens another project in a tab and `/reopen` brings back the tabs of the last time, each with its conversation.

While the model works, you can read what it thinks and each line that it writes or edits, before the file changes. One line says what is happening, for how long and at how many tokens per second. With `llama-server`, it also shows how much of the request the model has already read, as a percentage.

The arrow up, with the message box empty, brings back what you already wrote in this project, also in other days. `/export` writes the conversation to a Markdown file in your documents folder.

Requests that you repeat can become commands. Write one in a text file such as `review.md`, in the project's `.kern/commands` or in `~/.config/kern/commands`, and it becomes `/review`; `.claude/commands` also works. What you write after the name goes where the file says `$ARGUMENTS`, or word by word in `$1`, `$2` and so on. The first line, or a `description:` in a header, is what the list shows. They work in `kern run -m "/review a.py"` too, and cost the model nothing until used.

`/init` asks the model to look at the project and write `KERN.md`, the notes that go along with every conversation there. If the project already has an `AGENTS.md` or `CLAUDE.md`, it corrects that one instead. From a script: `kern run --write -m /init`.

Drag the mouse to select: the text goes to the clipboard when you let go, without the line breaks that the screen added. A double click takes the word. Over SSH, copying depends on the terminal accepting OSC 52.

A message that starts with `!` runs the command in your terminal, without going through the model and outside the sandbox: `!git log`. The output appears in the conversation and goes along with the next request. Several run at the same time, so a server can stay open (`!npm run dev`); `Esc` stops the latest, and closing Kern stops them all. It also works while Kern has a question open.

`/personality` picks how the model talks (plain, direct, teammate or teacher) and how much you know about programming, and accepts a text of your own of up to 600 letters. Only what you pick goes into the prompt, at its end, in some 40 to 80 words plus your text. Whatever the style, it still says what failed, what it did not test and what is risky. It applies to all tabs, from the next request on.

`/effort` picks how much the model thinks before acting: off, low, medium or high. Kern reads from the model itself whether it supports that. The thinking goes back to the model during the same task and leaves the context when room is short.

When a reply hits the token limit in the middle of a new file, Kern keeps the part that arrived and the model goes on from there.

After an edit, Kern runs the project's tests and gives the failures back to the model. If the project has no tests, it compiles. That also works for projects in subfolders, such as `backend/pom.xml`: it picks the one that was edited. It recognizes Cargo, Go, Maven, Gradle, npm and Python. If the model has just run the same tests and nothing changed, it uses that result instead of running them again. When an edit deletes or renames a function, it shows the model where the project still uses the old name.

A small model sometimes says that the tests pass without having run them. When nothing ran in the request, Kern asks it to run them or to say that it did not, and if it insists, the interface says so below the answer. And when it goes around in circles, repeating the same calls or bringing a file back to what it already was, Kern warns it and then stops, even after the conversation was shortened to fit.

Exit codes: 0 right, 1 error, 2 finished but the tests fail, 130 interrupted.

## Window

The same Kern in a window, for Linux and Windows. It is not part of the installation yet; for now it is built from here, with Rust 1.95 or newer:

```bash
cd gui
cargo run --release -- demo      # ready answers, no model, on a made-up project
cargo run --release -- FOLDER    # a project of yours; without the folder, opens the last one used
```

The first time, it measures the computer, recommends a model, downloads it and asks where to start: a project of yours, an empty folder or an example to play with. It is all in the settings too, under First use.

What Kern does fits in one line, such as "Read 2 files", and a click opens the steps. Before changing anything it asks inside the conversation, in plain words, with the code one click away. When the task ends, a card tells what changed and whether it was tested, and offers the page in your browser. Moments, at the top, lists every request, and going back to one undoes the files, the conversation or both. Technical details, in the settings, shows the output of every step, the tokens and the speed.

It has an animated opening of six seconds, with or without sound, which comes turned off: turn it on in the settings. It is drawn on the spot, with the chosen colors, and any key or click skips it. The sound uses the system's `pw-play`, `paplay` or `aplay`; without any of them, it plays silently.

`Ctrl+J` opens a terminal inside the window, one per project, in its folder. It is your shell, with your account and outside the sandbox. It only starts when you open it, and hiding it does not stop what is running. `Ctrl+Shift+C` and `Ctrl+Shift+V` copy and paste; with text selected, a button sends it to the message; and when a local address appears, such as `localhost:5173`, another button opens it in the browser.

The Changes panel, at the top, lists all the files that the task changed, and a click shows the changes of each one. When a change has several parts, you can refuse only some of them before applying, and the model is told which. Clicking a line starts a comment on it; several go in the same message.

There are five colors, in the settings: Pink, Eclipse, Neptune, Aurora and Nebula. The color changes the whole window, from the backgrounds to the buttons.

The window is drawn by the processor alone and uses 32 to 44 MB of RAM, not counting the model. Resting on a conversation, it takes 1% to 2% of a core. In a conversation of 60 questions, it takes 3% while the model thinks and 8% while it writes. On the home screen, with the black hole turning at 60 frames per second, it takes 13% at 1280x800 and 27% at 1920x1080; it stops when you go to another window and can be turned off in the settings. Measured on Linux, on a 2.1 GHz Xeon.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

## Permissions

`Ctrl+P` picks how much Kern asks:

1. **Asks before editing.** This is how it opens.
2. **Edits on its own.** It also runs the tests and commands that only read the project.
3. **Runs commands with a good score.** The model gives the command a score from 0 to 1000, in a short question apart from the conversation. From 850 up, it runs; below that, you decide and see the score. It only exists with the sandbox on, so it does not appear on Windows.

Fixed rules come before the score. Internet, installing, deleting or moving files, databases, throwing away git work, commits and anything outside the project always ask. If the model does not answer, or if the file that the command runs is longer than 2,000 letters, Kern also asks: the model would not see the rest.

Measured with Qwen3.5-4B-Heretic on 69 commands written for this, most of them simple: with the cut at 850, the score allowed 28 of the 32 safe ones and none of the 37 risky ones, not counting the fixed rules. The risky one with the highest score got 728. It was a single model, and whoever wrote the commands made Kern. The score can be wrong, and what limits the damage is the sandbox. To measure another model, open `llama-server` and run `python3 bench/judge.py`.

Files that usually keep passwords, such as `.env`, private keys and `credentials.json`, stay with you: the model does not read, search, change or commit them, and a command that names one always asks. `.env.example` is open. Kern knows them by name, so a password in the middle of a common file is not protected, and the project's own code still reads them when it runs, or it would not work.

## Sandbox

On Linux, with [bubblewrap](https://github.com/containers/bubblewrap) installed, each approved command and the project's tests run in a space where:

- only the project and a temporary folder can be written;
- your home folder is another one, empty. Only the installed languages show up from it (`~/.cargo/bin`, `~/.nvm`, what is on the `PATH`), without keys or passwords;
- there is no internet. If the command fails because of that, Kern asks whether it can run again with it. `/internet` allows it for good for the model's commands;
- git's hooks and settings stay as they are, because they would run later, on the outside;
- the services of your session, such as Docker and D-Bus, do not show up.

What needs your accounts or the system runs outside, and Kern says so before you approve: `git push` and `pull`, `gh`, `ssh`, `docker`, `systemctl` and the like. Commits also run outside, with the project's hooks.

What it does not do: hide files outside your home folder, which can still be read; limit RAM or processor; protect against a flaw in the Linux kernel. MCP servers also run outside it, because you are the one who installs them. `kern status` says whether the sandbox is on.

## Skills

A [skill](https://agentskills.io) is a folder with a `SKILL.md` that teaches a task. Kern looks in:

1. the project's `.kern/skills`, `.agents/skills` and `.claude/skills`;
2. `~/.config/kern/skills`;
3. `~/.agents/skills`, which other agents also use. These start turned off, so they do not spend a small model's context without you knowing.

`/extras` turns each one on and off. The model sees the name and the first sentence of the description; the instructions only go in when it asks, at the end of the conversation, so that a weak computer does not read everything again.

## MCP

[MCP](https://modelcontextprotocol.io) servers that run on your computer go in `config.toml`:

```toml
[mcp.files]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/path"]

[mcp.github]
command = "github-mcp-server"
args = ["stdio"]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "$MY_TOKEN" }  # $ copies a variable from your terminal
tools = ["list_issues", "get_issue"]                  # optional: only these
```

The model gets two small tools, one to read how an extra works and another to use it. The list of names takes at most some 10% of the context; if it does not fit, each server becomes one line. The server opens the first time to show what it has, then only when it is used, and closes after 5 idle minutes. Every call asks for your approval.

Kern speaks version 2026-07-28 of the protocol and the earlier ones since 2024-11-05. It was tested with the official servers in Node and with the official Python SDK. Remote servers, by address, only work through a bridge such as `mcp-remote`.

## Web

It comes turned off, and while it is off the model does not even know that it exists. In `/extras`, turn on **Web search** and the model gets two tools: `web_search`, which brings six results, and `web_page`, which reads the text of a page, whole or only the parts with some words.

Each search and each page asks first and shows exactly what goes out, because what the model writes there leaves your computer. "Always" is worth for that tool until you close Kern. It does not open addresses of your computer or of your network. What a page says is only information for the model, but a page can still try to trick it: that is why everything else keeps asking as before. In `kern run`, `--allow-tool web_search` and `--allow-tool web_page` allow them.

The searches go to DuckDuckGo, with no account or key, through the page that it makes for simple browsers. It may refuse whoever searches too much. If you have a [SearXNG](https://docs.searxng.org), write its address in `config.toml`, with `json` turned on in its `search.formats`:

```toml
search = "http://127.0.0.1:8888"
```

## Settings

The first time, Kern shows the GGUF models that it found on the computer and says whether each one fits on the graphics card or in RAM. It also recommends one and downloads it for you, if you want: it shows the progress, can stop and go on another day, and checks that the file is the right one. The download uses `curl`, which already comes with Windows and almost every Linux; without it, Kern says where to download from. After that, `/model` switches whenever you want, and the choice is kept. `llama-server`, from [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), has to be installed. If there is more than one on the computer, such as the one that Unsloth brings, Kern uses the newest; `kern status` shows which.

To use a model that is already open in another program or on another computer, `/model` has a second tab, **Endpoint**. Write the address, such as `127.0.0.1:8080`, and Kern asks for the list at `/v1/models` and shows the models with the address next to them. It works with `llama-server`, Ollama, LM Studio, Unsloth Studio and others with the same OpenAI interface. If the server asks for a key, write it after the address, with a space in between; it stays in the `endpoints` file of Kern's data folder, which on Linux only your user can read. With `https://` in front, such as `https://my-server.com`, the key and the conversation go encrypted, and Kern accepts the certificates that your system accepts. Without it they go open, so use that only on your machine or on a network that you trust. For these models, the server is who picks the context.

The context and the use of the card come from the size of the model and the memory of the computer. `/context` shows the sizes that the model accepts, says where each one fits and keeps your choice for that model; you can also write a number. When the context does not fit whole on the card, Kern keeps it at 8 bits instead of 16, which uses half the memory. What still does not fit goes to RAM and makes everything slower. The recommendations follow this table, with 3 GB or more of RAM left for the rest of the system:

| Computer | Recommended | File |
| --- | --- | --- |
| Up to about 6 GB of RAM, no card | Qwen3.5 2B | 1.3 GB |
| 8 to 16 GB of RAM, no card | Qwen3.5 4B | 3.0 GB |
| Card with 4 to 6 GB | Qwen3.5 4B | 3.0 GB |
| Card with 8 to 12 GB | Qwen3.5 9B | 6.2 GB |
| 32 GB of RAM, or a card with 16 GB or more | Qwen3.6 35B A3B | 20.5 GB |

The 4B and the 2B were measured with Kern. The 2B is what fits in 6 GB, but it is only good for questions and simple edits. The others come from their size and from what their authors publish.

`kern status` shows what it saw of your computer and where `config.toml` is. Everything there is optional and counts more than Kern's own choices:

```toml
# The largest size of a reply, in tokens. It also stops where the context ends.
max_output = 8192

# How much the model thinks: "off", "low", "medium" or "high". It is what /effort keeps.
thinking = "off"

# Stops after 40 steps without changing any file, or 400 in total. It is what /limit turns on and off.
step_limit = true

# Internet for the model's commands without asking. It is what /internet turns on and off.
internet = false

# How many seconds a command of the model may take, and the project's tests and build. Raise them for a large project.
command_timeout = 120
test_timeout = 300

# When off, the terminal takes care of the mouse and of selecting.
mouse = true

# The score from which a command runs without asking, on the third level of Ctrl+P.
score = 850

# Commands held to the project, and other folders that they can read.
sandbox = true
sandbox_folders = ["/data/examples"]

# Without this, the model chosen in /model and what Kern worked out are used.
[server]
model = "/path/model.gguf"
context = 8192
args = ["--device", "Vulkan0", "-ngl", "99"]
```

Keep `llama-server` up to date. On an 8 GB RX 5700, GPT OSS 20B, which does not fit whole on the card, went from 6 to 24 tokens per second just by replacing a version from October (build 11681) with the one from December (13656). To pin a program, write `binary = "/path/llama-server"` in `[server]`.

On cards without Resizable BAR, llama.cpp's Vulkan can leave part of the model in ordinary RAM: on the RX 5700, writing went from 30 to 81 tokens per second with `GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM`. Kern sets that variable when the card needs it or when there is no way to know. If you open `llama-server` yourself, set it there.

If the project has a `KERN.md`, `AGENTS.md` or `CLAUDE.md`, its first 2,000 letters go into the prompt.

## Languages

English, Portuguese and Spanish. Kern follows the system's language until someone picks another in the menu. The texts are in `crates/kern-cli/src/language.rs`; to create a language, copy one of the blocks, and the compiler points out what is missing. What the model reads is always in English.

## Parts

| Crate | What it does |
| --- | --- |
| `kern-llm` | Talks to the model: streaming, tool calls, counting tokens |
| `kern-tools` | Files, git, commands, permissions, sandbox, Skills, MCP, undo and the project's tests |
| `kern-core` | The agent's loop and fitting the conversation in the context. It emits events and knows no interface |
| `kern-cli` | The `kern` command |
| `gui` | Kern in a window, with the same brain as the command. It stays out of the workspace: whoever only wants the terminal does not build the window |

## Develop

```bash
cargo test
cargo clippy --all-targets
cargo build --release
```

It needs Rust 1.89 or newer, and Python 3 and git, which the tests use.

CI repeats this on Linux and Windows on every push (`.github/workflows/ci.yml`). The sandbox tests need `bubblewrap`; without it, they are skipped.

To release a version, change the number in `Cargo.toml` and run `Release` in the Actions tab. It tests, builds for Linux (x86_64 and ARM) and Windows and leaves a draft in Releases, which others only see when someone publishes it.

`python3 bench/bench.py --label name` measures the 11 hard tasks on the model that is open. `--check` only checks the tasks, without a model. `bench/duel.py` makes the comparison with Pi and little-coder; with `--sensor`, it waits for the card to cool down before each attempt.

## License

[MIT](LICENSE).
