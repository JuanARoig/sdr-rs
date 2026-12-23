# Running sdr-rs from scripts

| SDR++ | sdr-rs |
| --- | --- |
| `--root` or `-r` | `--import-sdrpp /path/to/profile` reads settings for this run. The GUI uses its own settings folder. |
| `--server` or `-s` | `--server 127.0.0.1:5259` starts a server on this computer. |
| `--addr` or `-a` | Include the host in `--server HOST:PORT`. For a client use `--source sdrpp --address HOST:PORT`. |
| `--port` or `-p` | Include the port with the host. |
| `--autostart` | Command-line reception starts immediately. Use `--seconds 30` to limit a run. |

Run `sdr-rs --help` for input, output and recording options. Choose the bind address explicitly before sharing a receiver.

## Audio and I/Q files

Use `--record-rate 44100` with `--audio-out station.wav` for 44.1 kHz WAV audio. The default is 48 kHz.

Open a SigMF capture with `sdr-rs --source raw --address capture.sigmf-meta`. Keep the matching `.sigmf-data` file beside it.

With the [desktop helper](v0.19.0.md#desktop-decoders) installed, add `--decoder dab --dab-audio` for the first audio service or specify a label with `--dab-service "BBC Radio 2"`.

## Instant replay and schedules

On desktop and Android, open **Controls->Recorder**. **Instant replay** keeps the most recent 15 to 60 seconds of mixed audio in memory. Enable I/Q separately. Changing the center frequency clears I/Q history. Save either buffer as a stereo WAV in the output directory.

Under **Schedule**, choose a channel, start time, duration and action. Add jobs in priority order, then arm the schedule. Keep the receiver running. Stopping reception disarms the schedule. Jobs use local time unless you select UTC.

For the command line, run `sdr-rs --source rtl --schedule jobs.json`. Recordings go beside the JSON file. Replace the date and time in this example.

```json
[
  {
    "start": "2027-01-01 18:30",
    "utc": true,
    "repeat": "Daily",
    "seconds": 300,
    "vfo": 1,
    "hz": 99900000,
    "mode": "WFM",
    "action": "Audio"
  }
]
```

Choose `Once`, `Daily` or `Weekly`. Actions are `Tune`, `Audio` for the selected channel, `IQ` for the full baseband and `Meteor` for a timed soft symbol file. Enter the satellite pass time yourself. Long WAV recordings continue in numbered files.

The first active job has priority. Scanning and manual recording take precedence over scheduled jobs. Pausing or changing the scheduled frequency or mode ends the job. After sleep the receiver records the rest of an active time slot and skips expired ones. Local repeats use the first occurrence of a repeated clock time and skip nonexistent times.
