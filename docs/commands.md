# Running sdr-rs from scripts

| SDR++ | sdr-rs |
| --- | --- |
| `--root` or `-r` | `--import-sdrpp /path/to/profile` reads settings for this run. The GUI uses its own settings folder. |
| `--server` or `-s` | `--server 127.0.0.1:5259` starts a server on this computer. |
| `--addr` or `-a` | Include the host in `--server HOST:PORT`. For a client use `--source sdrpp --address HOST:PORT`. |
| `--port` or `-p` | Include the port with the host. |
| `--autostart` | Command-line reception starts immediately. Use `--seconds 30` to limit a run. |

Run `sdr-rs --help` for input, output and recording options. Choose the bind address explicitly before sharing a receiver.
