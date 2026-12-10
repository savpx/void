Void @VOID_VERSION@ - portable Windows x64 build
=======================================

Void is a minimal, user-space disk cleanup tool for Windows. It scans a fixed
whitelist of user-level locations, shows how much space can be reclaimed and
why each category is safe, and deletes only after you confirm. Files normally go
to the Recycle Bin, so they can be restored until the bin is emptied. The
exception is regenerable data such as browser, chat and package caches,
thumbnails, error reports and crash dumps: Void deletes those permanently by
default, after a one-time warning, because they rebuild themselves. Turn that off
in Settings -> PERMANENT DELETE. %TEMP% always goes to the Recycle Bin. If the bin
cannot hold a file (for example, it is disabled, full, or on a volume that does
not support it), Windows may delete the file permanently. Void reports every
permanent deletion as such.

How to run
----------
1. Extract the zip to a folder you can write to.
2. Double-click Void.exe.

No installer is needed. Void does not require administrator rights and does not
show a UAC prompt.

Windows 10 1809 or newer (x64) and the WebView2 Evergreen runtime are required.
WebView2 is preinstalled on supported Windows versions.

Windows SmartScreen
-------------------
This build is not code-signed, so Windows SmartScreen may show a warning the
first time you run it. If you trust the download, click "More info -> Run anyway".
Do not run a copy from an unknown source.

Logs
----
A real clean writes one log per run to:

  %LOCALAPPDATA%\Void\logs

Dry runs do not create a log. Void recycles logs older than the retention
setting (30 days by default) to the Recycle Bin.

Checksum
--------
SHA-256 (Void.exe): @VOID_SHA256@

The SHA256SUMS file next to the zip has one line per download: the SHA-256 of
the zip and of the installer.

Source and license
------------------
Source code: https://github.com/savpx/void
License: GNU General Public License, version 3 only (GPL-3.0-only).
Full license text: https://github.com/savpx/void/blob/main/LICENSE
Copyright (C) 2026 savpx.
