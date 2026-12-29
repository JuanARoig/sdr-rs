# sdr-rs privacy policy for Mac and iPad

sdr-rs processes radio signals on your device. The developer does not collect or sell personal data, track you, show ads or use third-party analytics.

## Receiver access

On Mac, sdr-rs can read radio samples from a USB receiver or a sound card. If you select a sound card as the source, macOS may ask for microphone access. The app uses the selected audio input to receive I/Q samples.

On iPad, USB reception uses the RTLBridge driver or the bundled sdr-rs driver, depending on your version. In versions with the bundled driver, saving or loading a receiver profile uses a local identifier derived from the receiver model and serial number.

If you enter receiver coordinates, sdr-rs uses them on your device to calculate distances and bearings.

## Storage and deletion

Settings, bookmarks and recordings stay on your device unless you share or sync them. The app uses file metadata to manage recordings and the system clock to time reception and playback.

Saved recordings remain until you delete them. On Mac, use Finder to remove them from your recording folder. On iPad, use Recordings in the app or the sdr-rs folder in Files. Your backups and synced folders may contain copies. You can remove those through the service you use.

You can change settings and remove bookmarks in the app. You can revoke microphone or local network access under Privacy & Security in System Settings on Mac or Settings on iPad.

## Network connections

USB reception and file playback work offline. When you select a network receiver, its server can see your network address and tuning requests. On Mac, you can also search for receivers on your local network, send audio or I/Q samples to a destination you choose, or allow remote control of the receiver. Use a trusted network.

The developer does not receive these streams or keep a copy of your recordings. Third-party drivers, plugins and services you choose have their own privacy practices.

## Contact

[Contact the project on GitHub](https://github.com/JuanARoig/sdr-rs/issues). Issues are public. Please leave out personal information and recordings.
