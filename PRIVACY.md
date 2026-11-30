# Privacy policy

laele viewer has three parts: the desktop app that streams (`broadcaster/`), the relay with its Discord bot (`server/`) and the Discord Activity that viewers open (`activity/`). There is no central service run by the project: each group runs its own relay, so the person operating that relay is the one who receives the data below.

## Desktop app (laele viewer)

The app connects only to:

- **The relay address you type in.** It sends the relay password, your signed Discord session (only your Discord user ID), and, while you are live, your chosen screen or window and your computer's audio. Nothing is recorded by the relay: video and audio are forwarded to viewers and dropped.
- **The Discord app on your computer** (local connection), only when you click *Link Discord account*, to ask Discord for your authorization.
- **GitHub** (`api.github.com`), when the app opens and when you open the update panel, to check for a new version, and when you click *Update*, to download the installer. GitHub sees your IP address, as with any download.

Your settings (relay address, password, Discord session) and a log file stay on your computer. The log never contains the password. It is only shared if you send it to someone yourself.

## Relay and Discord bot

The relay keeps data in memory only while it runs, except for the list of bot messages it still has to delete (`server/avisos-pendentes.json`). It uses:

- From Discord, through the bot: the streamer's nickname, avatar and current voice channel, to show the name and post the "is live" message in that call. For viewers, the Activity session (instance ID) is checked with Discord to find which server it was opened in.
- IP addresses, in memory for 10 minutes, to block repeated wrong passwords or room codes.
- Its console log: names of people who start and stop streaming, blocked IP addresses, and short diagnostics from viewers who cannot decode the video (browser, screen size, graphics card name).

## Discord Activity

The Activity talks only to the relay that serves it. It sends the Activity session ID and any room code typed in. It stores the volume you chose for each streamer in the browser storage of the Activity, on your device only.

## Contact

Open an issue at https://github.com/Vyascheslav69/laele-viewer/issues.
