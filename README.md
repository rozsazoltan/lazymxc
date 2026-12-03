# lazymxc

A directory-based terminal UI for [Microsoft MXC](https://github.com/microsoft/mxc), inspired by LazyGit and LazyDocker. It controls one persistent container at a time, using the MXC configuration files in the current directory. No global container registry, database, or daemon.

> **Status:** experimental MVP, source distribution. Build and runtime verification on Windows is still required. This is not a Microsoft product. The example uses IsolationSession, not a filesystem-redirection sandbox.

## Requirements

- Windows with the MXC backend you intend to use; run `wxc-exec --probe` before provisioning.
- MXC `wxc-exec.exe` supporting the stable 1.0.0 lifecycle contract.
- Rust 1.88+ (a current stable release is recommended), Cargo, and the Windows MSVC build tools when using the default MSVC target.
- A terminal supporting ANSI/VT sequences (Windows Terminal recommended).

### Install MXC with mise

Add to `~/.config/mise/conf.d/mxc.toml`:

```toml
[tools."github:microsoft/mxc"]
version = "latest"
asset_pattern = "mxc-release-binaries.zip"
bin_path = "x64"
```

```powershell
mise install
mise exec -- wxc-exec --probe
```

For repeatable deployments, pin an MXC release known to work on your machine instead of using `latest`. Do not upgrade MXC with a live container unless its ID compatibility has been verified; the official documentation warns that incompatible IDs may become inaccessible.

### Build lazymxc

From the extracted `lazymxc` source directory:

```powershell
mise exec -- cargo build --release
mise exec -- cargo test
```

If Rust is already on PATH, omit `mise exec --`. To install the built tool to Cargo's bin directory:

```powershell
mise exec -- cargo install --path .
```

This follows your Cargo configuration; it does not change Windows environment variables or install a system service.

Alternatively, keep the executable on your development drive:

```powershell
New-Item -ItemType Directory -Force D:\program\lazymxc
Copy-Item .\target\release\lazymxc.exe D:\program\lazymxc\lazymxc.exe
```

### Use an existing MXC project

If `D:\dev\mxc` already contains your JSON files and `container.id`, leave them in place:

```powershell
Set-Location D:\dev\mxc
mise exec -- D:\program\lazymxc\lazymxc.exe
```

Or provide a project directory explicitly:

```powershell
mise exec -- D:\program\lazymxc\lazymxc.exe --dir D:\dev\mxc
```

Use `--executor D:\path\to\wxc-exec.exe` to bypass PATH lookup. The default executable is `wxc-exec.exe` on Windows. The child process inherits the host mise environment; the tool does not rewrite it.

### Headless commands

Run one lifecycle operation without the TUI and stream the same output:

```powershell
lazymxc --dir D:\dev\mxc start
lazymxc --dir D:\dev\mxc stop
lazymxc --dir D:\dev\mxc status
```

`start` and `stop` exit non-zero when the project state is invalid or MXC fails. `status` reports only local files: MXC exposes no container status operation, so the runtime state stays unknown between runs.

`-q`/`--quiet` suppresses output: `start` and `stop` print nothing on success, and `status -q` prints nothing and exits `0` when `container.id` exists, `1` when it does not. Errors still go to stderr.

### Create a new project

```powershell
mise exec -- D:\program\lazymxc\lazymxc.exe --dir D:\dev\mxc\mise init
mise exec -- D:\program\lazymxc\lazymxc.exe --dir D:\dev\mxc\mise
```

`init` creates only missing example JSON files; it never provisions a container or replaces existing files. You can also use `i` inside the TUI to initialize an existing directory.

```text
D:\dev\mxc\mise\
├── provision.json    # backend and provision-time configuration
├── lifecycle.json    # start, stop, deprovision configuration
├── exec.json         # commandLine, timeout, optional cwd/env
├── container.id      # created by successful provision; keep it safe
└── .lazymxc.lock     # advisory per-directory operation lock
```

The folder name serves as the display name. No additional application-specific configuration format is required. The JSON files are UTF-8 without a BOM and are sent to the MXC CLI with routing flags. The `version` field is the policy schema version, not the executable version.

## Interface

```text
 LAZYMXC   mise / isolation_session
┌─ [1] Actions ──────────────┐┌─ Container / last observed state ─────────┐
│ b  Probe backends          ││ Path   D:\dev\mxc\mise                    │
│ i  Init templates          ││ ID     iso:...                            │
│ p  Provision               ││ State  Unknown (not queried)             │
│ s  Start                   ││ Task   Idle                               │
│ e  Run exec.json           │└──────────────────────────────────────────┘
│ c  Run command             │┌─ [3] Output / following ─────────────────┐
│ x  Stop                    ││ Project ready. Probe first.               │
│ d  Deprovision             ││                                           │
├─ [2] Config files ─────────┤│                                           │
│ ● provision.json           ││                                           │
│ ● lifecycle.json           ││                                           │
│ ● exec.json                ││                                           │
└────────────────────────────┘└──────────────────────────────────────────┘
 Tab: panel   j/k: move   Enter: select   r: reload   ?: help   q: quit
```

The diagram is a layout illustration, not a screenshot of a tested binary.

The Actions pane lists only the actions that make sense for the current state: `Init` while a sample config is missing, `Provision` before a local ID exists, `Start` when the last observation is stopped or unknown, and `Run`/`Command`/`Stop` while running. Unavailable shortcuts do nothing.

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` / `1`–`3` | Switch focus |
| `↑` / `↓`, `j` / `k` | Navigate the selected pane |
| `Enter` | Run selected action, or open selected config file in Notepad |
| `b` | Probe supported backends |
| `i` | Initialize missing sample configs |
| `p` | Provision container and save returned ID |
| `s` | Start session |
| `e` | Run the command from `exec.json` |
| `c` | Run a custom non-interactive command line |
| `x` | Stop session |
| `d` | Permanently deprovision after typing `DELETE` |
| `o` | Show output |
| `PageUp` / `PageDown` | Scroll output or config preview |
| `End` | Follow latest output / reset config preview |
| `r` | Reload files after external edits; invalidate last observed state |
| `?` | Show shortcut help |
| `q` | Exit (does not stop or delete container) |

## Typical lifecycle

1. Press `b` and inspect the probe output. IsolationSession requires OS support.
2. Press `i` if you do not have configuration files yet.
3. Press `p` once to provision. Existing `container.id` prevents accidental duplicate provisioning.
4. Press `s` to start the session. Repeating start/stop may return an OS error; do not assume idempotence.
5. Press `e` to run the default command (`whoami` in the sample). Press `c` to enter another command, such as `cmd.exe /c set USERPROFILE`.
6. Press `x` to stop without removing the container. Start it again when needed.
7. Press `d` and type `DELETE` only if you intend to remove the container permanently, including its isolated user and potentially its data. Stop first if needed. The ID file is removed only after a successful MXC result; configurations remain.

Custom commands are passed as `process.commandLine` in a temporary copy of `exec.json`; your original file is not modified. The configured `process.cwd` is the workload working directory, distinct from the host project's config directory. Commands follow MXC's command-line quoting rules; for IsolationSession see the official schema's quoting section. For example, an unquoted executable name or a simple `cmd.exe /c set USERPROFILE` is a good starting point.

This MVP captures output asynchronously with stdin closed. It does **not** implement an interactive shell, a PTY, cancellation, process monitoring, automatic mise wrapping, or profile relocation. The sample exec timeout is 30 seconds; edit `exec.json` for longer commands. Quitting is blocked during a running operation to reduce the risk of losing a provisioned ID. A forced termination can still interrupt lifecycle operations.

## State and recovery

- `container.id` is an opaque MXC ID, not a display name or status. Do not edit or delete it to simulate deprovisioning. Back it up securely until the container is removed.
- The UI displays only the last successful lifecycle operation in the current app instance. The actual OS state may differ, particularly after actions outside lazymxc. On reload it is marked unknown.
- The directory lock serializes operations by lazymxc instances in that directory. It cannot prevent operations through another MXC client or against the same copied ID in a different directory.
- Non-exec lifecycle calls are parsed according to MXC's result/error JSON envelope. `exec` and `probe` are displayed as ordinary process output. Error messages and exit status are shown in the output panel; logs are in memory only (last 2,500 lines), and long lines are split.
- Provisioning and ID persistence cannot be one atomic transaction with the OS. If persistence fails after MXC created an account, the recoverable ID appears in the output/error message. If provisioning is interrupted or the response is malformed, inspect MXC output before retrying; do not blindly create another container.
- A failed deprovision leaves `container.id` intact. If MXC succeeded but deleting the local ID file failed, the UI reports that explicitly. If MXC reports `stale_id`, verify externally before removing an obsolete local file.
- IsolationSession is a separate Windows user/session, not an automatic path redirection or a complete filesystem/network restriction mechanism. The example explicitly allows unrestricted networking. Existing tools and projects must be accessible to the isolated Windows account. No profile location on D: is guaranteed.

## Development

```text
src/
├── main.rs      # CLI, terminal lifecycle and event loop
├── app.rs       # app state, actions, keyboard events and workers
├── mxc.rs       # MXC command execution and protocol handling
├── project.rs   # project files, IDs, JSON templates and locking
└── ui.rs        # Ratatui panels, preview and modal dialogs
```

```powershell
cargo fmt --all
cargo test --all-targets
cargo clippy --all-targets
cargo build --release
```

The supplied GitHub Actions workflow runs tests on Windows and uploads the built executable. The distribution does not include a compiled binary. Unit tests cover configuration creation, ID persistence and envelope parsing, and a Unix-only mock-executor test covers the lifecycle wrapper without MXC. Windows integration still needs a real MXC-enabled host.

## References

- [MXC configuration schema](https://github.com/microsoft/mxc/blob/main/docs/schema.md)
- [Stable 1.0.0 policy](https://github.com/microsoft/mxc/blob/main/docs/containment-policy/1.0.0/policy.md)
- [Lifecycle protocol](https://github.com/microsoft/mxc/blob/main/docs/development/architecture/container-lifecycle.md)
- [IsolationSession backend](https://github.com/microsoft/mxc/blob/main/docs/development/architecture/backends/isolation-session/state-aware-rust.md)

## License

AGPL-3.0-or-later
