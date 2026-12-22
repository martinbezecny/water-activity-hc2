<p align="center"><img src="assets/icon-256.png" width="96" alt="Water Activity icon"></p>

<h1 align="center">Water Activity for the Rotronic HC2-AW-USB</h1>

<p align="center"><b>A free, open-source program for measuring water activity with the Rotronic HC2-AW-USB probe, written in Rust.</b></p>

<p align="center">Windows and Linux · No installation · Equilibrium detection · PDF reports</p>

![Water Activity during a measurement: the Aw curve in red, the temperature in blue, the equilibrium marker, and the sample name row](docs/images/main-window.png)

Water Activity reads your probe once per second and draws Aw and temperature on one graph. It marks the moment the sample reaches equilibrium, keeps every reading at the precision the probe reports, and saves the whole measurement to a file you can open again later, with or without the probe. When you need a report, it makes a one-page A4 PDF with the result, the probe and the full graph.

**Contents:** [Download](#download) · [What you need](#what-you-need) · [Measure a sample](#measure-a-sample) · [The graph](#the-graph) · [Equilibrium](#equilibrium) · [Files and reports](#files-and-reports) · [Troubleshooting](#troubleshooting) · [License](#license-and-credits)

## Download

| System | Download | Notes |
| --- | --- | --- |
| Windows 10 and 11 (64-bit) | [**water-activity-windows-x86_64.exe**](https://github.com/martinbezecny/water-activity-hc2/releases/latest/download/water-activity-windows-x86_64.exe) | One file. Double-click to start. |
| Linux (x86-64) | [**water-activity-linux-x86_64.AppImage**](https://github.com/martinbezecny/water-activity-hc2/releases/latest/download/water-activity-linux-x86_64.AppImage) | One file. Make it executable, then start it. |

All versions and their checksums (`SHA256SUMS.txt`) are on the [releases page](https://github.com/martinbezecny/water-activity-hc2/releases).

**On Windows**, the program is not signed, so the first start can show "Windows protected your PC". Click **More info**, then **Run anyway**.

**On Linux**, open a terminal in the download folder and run:

```
chmod +x water-activity-linux-x86_64.AppImage
./water-activity-linux-x86_64.AppImage
```

The AppImage runs on Linux with glibc 2.31 or newer, for example Debian 11, Ubuntu 20.04 and newer versions of both.

## What you need

- A **Rotronic HC2-AW-USB** probe, connected by USB.
- **Windows:** the FTDI USB driver. It comes with Rotronic's HW4 software and through Windows Update. You do not need to change any driver setting.
- **Linux:** permission to use the serial port. On Arch Linux your account must be in the `uucp` group, on Debian, Ubuntu and Fedora in the `dialout` group (see [Troubleshooting](#troubleshooting)).
- **Linux:** a file dialog: `xdg-desktop-portal-gtk` or `xdg-desktop-portal-kde`, or `zenity`. Most desktops have one. Without it, **Save measurement**, **Open JSON** and **PDF report** show a message instead of a dialog.

Only one program can talk to the probe at a time. Close HW4 before you measure with Water Activity.

## Measure a sample

1. Connect the probe and start Water Activity. The top bar shows **HC2-AW-USB** with a green dot, and the current Aw and temperature appear at the bottom.
2. Put the probe on the sample, then click **Start measurement**. You do not need a name yet. Do not start earlier: a probe that is stable in room air can also reach equilibrium, and the program keeps the first one.
3. Watch the graph. The status says **Stabilizing** while the readings still change, and **Equilibrium reached** once they have settled. A dashed line marks that moment on the graph.
4. Click **Complete measurement**. The recording continues while you type the **sample name**. If the probe gave no reading at all, the empty measurement is discarded instead.
5. Click **Save measurement** to save the measurement as a file, and **PDF report** to make the report. You can do both, in either order. **Cancel** closes the name row and returns to the running measurement.

You can complete a measurement before equilibrium. The file and the report then say **Equilibrium not reached**.

If you close the window while a measurement has readings, Water Activity asks before it discards them.

**After a crash or a power loss**, start Water Activity again. It opens the unsaved measurement with all readings up to the interruption. Enter a sample name and save it, or click **Discard**. During a measurement, each reading goes to a recovery file, which Water Activity deletes after you save or discard the measurement. The file is in `%LOCALAPPDATA%\Water Activity` on Windows and in `~/.local/share/water-activity` on Linux.

While a measurement runs, Water Activity asks the system not to sleep, and tells you if the system refuses. The screen can still turn off. Closing a laptop lid can still put the computer to sleep, depending on the system settings. The time asleep then counts as run time, the curve has a gap, and the 5 minutes for equilibrium start again.

## The graph

- **Red** is Aw (scale on the left), **blue** is temperature in °C (scale on the right), over the time since the start.
- **Point at the graph** to see two flags with the exact Aw and temperature at that moment.
- **Zoom** with the **+** and **−** buttons or with the mouse wheel over the graph. The newest reading always stays at the right edge. **Full run** shows the whole measurement again.
- If the probe stops answering or is unplugged, the curve has a gap and the status shows **Signal interrupted**. The measurement continues when the probe is back.
- A measurement belongs to one probe. Readings from a different probe are not recorded: the status shows **Signal interrupted** until the first probe is back.
- If no reading arrives for 5 seconds, a dash replaces the values, so an old value never looks current.
- If the probe reports a humidity or temperature status other than `000` (normal), the reading is not recorded either, and the status shows **Signal interrupted**.

## Equilibrium

The sample is at equilibrium when, over the last 5 minutes of uninterrupted readings:

- Aw changes by less than **0.0001 Aw per minute**, and
- the temperature changes by less than **0.5 °C per minute**,

and both stay below these limits for a further **2 minutes**. The rates come from a straight line fitted to each curve. A missed reading, a lost connection, or readings more than 3 seconds apart restart the 5 minutes. After a damaged reply, Water Activity asks the probe once more, so a single transmission error does not cause a missed reading. The first moment that meets these conditions is marked and kept, even if the readings drift later. The status then tells you so, for example **Equilibrium reached at 07:00, now drifting**. After an interruption it says **checking again** until there is a new result. Every file and report records these settings and the method name.

## Files and reports

**Save measurement** writes one `.json` file with every reading, the sample name, the start time, the probe serial number and the settings above. If the file name you type does not end in `.json`, Water Activity adds it. **Open JSON** opens a saved measurement on any computer, with or without a probe, and shows it exactly as it was recorded. After saving, click the **Saved as …** line above the graph to open the folder.

When you open a file, Water Activity checks the stored equilibrium against the readings in the file. If they do not agree, for example because the file was edited, the file opens with a warning, the status shows **Equilibrium does not match the samples**, and a PDF report of it prints the warning. A file with a method that the program does not have shows **Equilibrium was not checked**.

**PDF report** makes a one-page A4 report: the sample name, the result, whether equilibrium was reached, the probe, the settings and the full graph. The report font covers Latin, Greek and Cyrillic letters. If the sample name has other characters, or is too long to leave room for the graph, Water Activity tells you and makes no report.

![A PDF report: sample name, Aw 0.260, 25.6 °C, Equilibrium reached, details and the full graph](docs/images/pdf-report.png)

If the reading at equilibrium differs from the latest reading, Water Activity asks which one the report should use. The reading at equilibrium is preselected. If you choose the later reading, the result in the report gives both times, for example "Equilibrium reached at 31:22, reading taken at 50:00".

![The PDF report dialog with two choices: At equilibrium, 31:22, 0.7478, 23.11 °C, and At report request, 50:00, 0.7480, 23.10 °C](docs/images/report-dialog.png)

For an opened or saved measurement, the second choice is called **At end of run**. If both readings are the same, or equilibrium was not reached, the report is made without asking. Developers who want to read the files can find the format in [docs/FILE-FORMAT.md](docs/FILE-FORMAT.md).

## Troubleshooting

**"No Rotronic USB port found."** Check the USB cable, close HW4, and unplug and reconnect the probe. If you have several USB serial adapters, choose the probe in the **Port** menu at the top right.

**Linux: "Cannot open /dev/ttyUSB0: Permission denied".** Add your account to the serial port group, then log out and in again:

```
sudo usermod -aG uucp $USER      # Arch Linux
sudo usermod -aG dialout $USER   # Debian, Ubuntu, Fedora
```

**Linux: the AppImage does not start and reports `GLIBC_2.31` not found.** Your Linux is older than Debian 11 or Ubuntu 20.04. [Build the program from source](BUILDING.md) on your computer instead.

**Linux: "The file dialog did not open."** Install `xdg-desktop-portal-gtk` (or `xdg-desktop-portal-kde` on KDE Plasma), or `zenity`, with your package manager. Then log out and in again.

**Linux: the AppImage reports a FUSE error.** Start it with `./water-activity-linux-x86_64.AppImage --appimage-extract-and-run`.

**Windows: the probe is listed under "Other devices" with a warning sign.** The FTDI driver is missing. Install HW4 or the FTDI VCP driver, or let Windows Update find it. More details are in [docs/WINDOWS.md](docs/WINDOWS.md).

**The program closes or does not start.** Read `water-activity.log` in the folder of the recovery file (see [Measure a sample](#measure-a-sample)). It holds the errors with their times. Please attach it if you [report a problem](https://github.com/martinbezecny/water-activity-hc2/issues).

## Building from source

Water Activity is written in Rust. Instructions for developers are in [BUILDING.md](BUILDING.md).

## License and credits

Water Activity is free software by Martin Bezecny, licensed under either the [MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option.

It uses the [Lucide](https://lucide.dev) icons (ISC license) and the [Noto Sans](https://fonts.google.com/noto/specimen/Noto+Sans) font (SIL Open Font License 1.1), and it is built with [egui](https://github.com/emilk/egui). Details are in [assets/README.md](assets/README.md).

Water Activity is an independent project. It is not made, endorsed or supported by Rotronic. Rotronic and HW4 are names of their owners.
