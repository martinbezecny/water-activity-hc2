# Windows and the HC2-AW-USB probe

Verified on 2026-12-07 with Windows 11 Pro build 10.0.26300.9974 (a VM with the probe passed through by USB), the FTDI driver CDM 2.12.36.20 (provider FTDI, `oem21.inf`, dated 2024-10-28) and `ftd2xx.dll` 3.2.21.1 that the PC already had.

## No setting is needed

The probe's USB interface is an FTDI FT232R (USB ID 0403:6001). By default Windows binds only the FTDI bus driver ("USB Serial Converter" under Universal Serial Bus controllers) and creates no COM port for this probe. Rotronic's HW4 talks to the FTDI driver directly through `ftd2xx.dll`. Water Activity does the same when the probe has no COM port: the Port menu then lists it as `D2XX ROASKBYC` (the adapter serial), and Port: Automatic selects it. No Windows setting and no administrator rights are needed, as long as the FTDI driver is installed (it is wherever HW4 works).

Only one program can use the probe at a time. Close HW4 before you start a measurement, and the reverse.

## Optional: a COM port

If the FTDI **Load VCP** setting is on, Windows also creates a COM port, and Water Activity uses that port instead of D2XX:

1. In Device Manager, under **Universal Serial Bus controllers**, right-click **USB Serial Converter**, then **Properties**.
2. On the **Advanced** tab, tick **Load VCP**, then click **OK**.
3. Unplug the probe and plug it in again; **Ports (COM & LPT)** then lists **USB Serial Port (COMn)**.

Windows then reports the port as manufacturer "FTDI", product "USB Serial Port (COMn)" and adapter serial `ROASKBYCA` (the driver appends a channel letter), so the program takes it as the only FT232 port. Both ways read the same probe serial `0061823244` from the reply.

## Missing driver

If the probe appears under **Other devices** with a warning sign, the FTDI driver is missing. Install the FTDI CDM driver from FTDI or from Windows Update. Without `ftd2xx.dll` the program cannot list the probe through D2XX.
