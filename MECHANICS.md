# Mechanics

Values the app uses, where they come from, and which are estimates.

The original is an iPhone/iPad app (Flutter with Swift and Objective-C) running on the Mac.
Ghidra could not decompile it on this Mac, so values were read from the program's
code with a disassembler, method symbols and its English text table. Addresses are in
the main program `HikConnect` (arm64).

## Read from the original

| Value | Setting | Source |
|---|---|---|
| Playback speeds | 1/8X, 1/4X, 1/2X, 1X, 2X, 4X, 8X (7 steps, 1X the default) | speed table built in the function at 0x102c5158c |
| Live-view window division | 1, 4, 9, 12, 16 windows; the layout grows to the next size that fits the cameras opened | window-count rule in the function at 0x10165f81c |
| 12-window grid | 3 rows x 4 columns | same function, 0x10165f81c |
| Most live windows | 16 | same function, 0x10165f81c |
| Messages kept | 7 days | English text table (message about messages kept 7 days) |

## Estimated (not found in the original)

| Value | Setting | Why |
|---|---|---|
| Entry delay / exit delay | 30 s each, adjustable 0–120 s | common alarm-hub default |
| Arming / disarming time | 1.5 s | stands in for the server round-trip |
| Most playback windows | 4 | the original's playback screen shows up to 4 |
| Recordings kept | 30 days | typical cloud/SD retention |
| Timeline spans | 24 h, 12 h, 6 h, 2 h (default), 1 h, 30 min, 10 min | zoom steps chosen to feel like the original |
| Skip back / forward | 30 s | |
| Live picture refresh | every 0.1 s for demo cameras; network camera still picture every 1 s | |
| HD / Basic picture | 384x216 / 192x108 pixels for demo cameras | |
| Recording a clip | 5 pictures a second, up to 60 s, saved as GIF | |
| Verification code | 6 capital letters | the original's device label format |
| Demo events | 24–40 a day; 45% people, 30% vehicles (road scenes only), rest motion | |
| Night (IR) picture | before 05:00 and after 20:00 | |
