# Windows 11 in a container

To use ghh on a real Windows by hand, without a second computer:
`just windows-vm start`. The list of what is tried there is
[WIN_TESTING.md](WIN_TESTING.md).

It is [dockur/windows](https://github.com/dockur/windows): a container
that runs QEMU, which runs Windows as a virtual machine. Needs Linux with
KVM (`/dev/kvm`), Docker, `openssl` and `ssh`; about 7 GB of download, up
to 64 GB of disk and 8 GB of memory while it runs.

| File | Role |
|---|---|
| `vm` | `start`, `stop`, `remove`, `ssh`: the one place that knows the image, the ports and the folders |
| `WIN_TESTING.md` | the list of what is tried there by hand, and what must be seen |
| `oem/install.bat`, `oem/setup.ps1` | run once inside Windows at the end of its installation: the OpenSSH server, open only to the key `vm start` made, and Git for Windows |

## Use

```sh
just windows-vm start        # the first time: Windows is downloaded and installed, 20 to 30 minutes
docker logs -f ghh-windows   # how far it is
just windows-vm ssh          # a shell inside (cmd.exe), when the installation is over
just windows-vm ssh ver      # or one command
just windows-vm stop         # shut it down; `start` brings it back in a minute
just windows-vm remove       # the container goes, the disk stays
```

- The screen: <http://127.0.0.1:8006> in a browser, or a remote desktop
  client on `127.0.0.1:3389` (user `ghh`, the password is in
  `~/vm/ghh-windows/password`).
- Files in and out: `~/vm/ghh-windows/shared` is drive `Z:` on the screen
  and `\\host.lan\Data` everywhere, also through ssh, which has no `Z:`.
  Put `ghh.exe` there: the artifact `ghh-windows` of a by-hand Windows run
  (`gh run download <run> -n ghh-windows -D ~/vm/ghh-windows/shared`).
- Faster than a run, for a change that is tried again and again: the
  container of `just check-windows` builds a `ghh.exe` too, in a minute
  (`cargo build --release -p tool-ghh --target x86_64-pc-windows-gnu`
  in place of its clippy). Another compiler than the one of a release:
  good for what ghh does, not for what the shipped file needs.
- ghh through ssh: `just windows-vm ssh -t`, then `C:\ghh\ghh.exe <repo>`.
  A network drive is slow and no place for a repository: copy `ghh.exe`
  to the disk of Windows first.
- Another place for the disk: `GHH_WINDOWS_VM=<folder>`.
- All of it gone: `just windows-vm remove`, then delete
  `~/vm/ghh-windows` and the image (`docker rmi`).

## What it may reach

Windows runs behind two walls, the virtual machine and the container. It
sees no file of the host but the shared folder, and nothing of the host's
programs.

- **Network.** Windows has the internet and can reach the local network
  and what listens on the host, like any machine plugged into it.
- **The image** gets `/dev/kvm`, `/dev/net/tun` and `NET_ADMIN`. That is
  more than a container has otherwise, and it is given to the scripts of
  the image, not to Windows. So the image is named by its digest in `vm`.
  Before the digest is changed, read `src/` of the project again.
- **Ports** are bound to `127.0.0.1` only. The screen on 8006 asks for no
  password: on another address anybody in the network could use it.
- **The shared folder** holds `ghh.exe` and repositories made for the
  test. Never a folder with anything else in it.
- **Windows** comes from Microsoft's servers, the evaluation of Windows 11
  Enterprise, good for 90 days and under Microsoft's terms for it. The log
  names the server it is downloaded from: the scripts know other places
  for when Microsoft cannot be reached, and those are not to be used.
- It does not start by itself: no `--restart`.
