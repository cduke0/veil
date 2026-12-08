# What Veil can see, and what it does with it

Veil's job is to look at your screen so it can hide private things before your viewers see them. That means it can see everything on your screen. Here is exactly what happens with that.

**What Veil looks at**
- The screen or window you're sharing, only while you're live or using practice mode.
- Text on that screen, read on your PC by Windows' built-in text recognition.
- Which windows are open, which apps they belong to, and the address of the page in your browser, so it can apply your rules ("always hide my bank", "always hide this page").
- If you turn on "Hide private windows": whether a browser window is a private one, from what Windows and the browser say about the window itself (never the page).
- Parts of Discord's own window (your DM list, open DMs, the channels you mark as private, invite links, account details, friend requests and your notes on people) so it can hide them. Which DM or channel you have open stays inside Discord: Veil's engine only hears "a DM is open" or "a private channel is open". For friend requests, Veil reads which people have a pending request inside Discord; their names and IDs never leave it.
- What you paste into a Discord message box, if "Ask before pasting secrets" is on, so it can ask you first when it looks like a password, key or seed phrase, or holds something you saved in the Secrets vault. The check runs on your PC, and Veil only learns what kind of secret it might be; the text itself is never saved or logged.

**What Veil does with it**
- Decides what to cover, covers it, and forgets it. Screen text is never saved, never logged and never sent anywhere.
- Counts what it hid (for example, "3 hidden: 2 emails, 1 password") so the Veil badge can show you.

**What Veil keeps on your PC**
- Your settings, including your personal word list, never-hide list and the Discord channels you mark as private (each one's ID and the name you see in Veil), in `%APPDATA%\Veil\config.json`. Only your Windows account can read them.
- If you use the Secrets vault: the passwords and keys you saved there, with the names you gave them, in `%LOCALAPPDATA%\Veil\vault.dat`, never in your settings file. The file is locked with Windows' own encryption (DPAPI) for your Windows account and this PC, so another account, another PC or a copy of the file can't open it. Veil never shows a saved value again (not even in the app), never logs one and never sends one anywhere; while Veil runs, the values stay inside its engine and are wiped from memory when they're removed. "Remove all" in the app deletes the file.
- Technical logs (errors and timings, never screen content) in `%LOCALAPPDATA%\Veil\logs`.
- While you're live, whether Veil turned on Discord's Streamer Mode and its Disable Sounds (two yes-or-no flags in Discord's own local storage), so they're turned back off even if Discord closes mid-stream.
- A short report after each protected stream, if "Save a report after each stream" is on (it is by default): how long it ran, how many things of each kind were hidden and when, and anything that came close. Never what was on screen, which window or page it was in, or which Discord channel. The last 20 by default, in `%LOCALAPPDATA%\Veil\reports`; you can turn them off or delete them all on the Reports page.
- The lifetime counter ("Veil has stopped 214 leaks"): totals by kind, in `%LOCALAPPDATA%\Veil\lifetime.json`. You can switch it off or reset it.
- If you set a PIN: a scrambled, salted check value of it (Argon2id) in `%LOCALAPPDATA%\Veil\lock.json`, never the PIN itself, and the number of wrong tries in a row. The PIN is never logged or shown anywhere, and Discord never asks for it. Deleting that file removes the PIN.
- Settings you export go only to the file you pick. That file has your word lists and rules in it, so keep it somewhere private; it never has your PIN or your pause picture.
- A downloaded update, until it's installed: the new `VeilSetup-<version>.exe` and a small `pending.json` (its version, its fingerprint and signature, and how many times installing it was tried), in `%LOCALAPPDATA%\Veil\updates`. Both are deleted once the update is in.
- The last version whose What's new you were shown (just the number, like `0.2.0`), in the Veil app's own browser storage, so the notes show once after each update.

**The update check: the only time Veil goes online**
- When "Install updates automatically" is on (General page, on by default), the installed Veil app asks GitHub for a small file describing Veil's newest release (`latest.json`), about a minute after it starts and then every 6 hours. Check now on the same page does the same once, even with the setting off.
- Only when that file names a newer version does Veil download the installer, from GitHub's release downloads. It is installed only if its fingerprint (SHA-256) matches and it's signed with Veil's release key; anything else is deleted. It installs when you restart Veil, never while you're streaming or practising.
- Nothing about you is sent: no account, no ID, no settings, no usage. GitHub sees the request like any download from its site, including your IP address, and the request names the program as `Veil-Updater`, with no version or device details. GitHub's own privacy policy covers what it does with that.
- Turn off "Install updates automatically" and Veil never connects to anything. You can still update by hand from the GitHub Releases page.

**What Veil never does**
- Send anything about you anywhere. Veil has no account, no analytics and no tracking, and apart from the update check above it never connects to the internet. It works offline.
- Upload crash reports. The option is off by default, and even when on, reports are only saved locally for you to share if you choose.
- Let anyone else control it. People watching your stream can't change or turn off Veil.

Veil is open source, so anyone can check all of this in the code.
