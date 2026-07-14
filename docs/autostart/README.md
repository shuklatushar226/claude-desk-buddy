# Running claude-desk-buddy for real (autostart)

The buddy is only useful when it's actually running (its HTTP listener on
`127.0.0.1:4991` is what hooks talk to). This guide gets it running as a proper
macOS app and keeps it up at login.

## 1. Build the real app (not `pnpm tauri dev`)

Native notifications and correct always-on-top / transparency behavior need a
**bundled** app. Dev mode runs the binary unbundled, where macOS often refuses
to display notifications.

```bash
cd ~/claude-desk-buddy
pnpm install
pnpm tauri build
```

Output (unsigned) lands in:

```
src-tauri/target/release/bundle/macos/claude-desk-buddy.app
src-tauri/target/release/bundle/dmg/claude-desk-buddy_0.1.0_*.dmg
```

Move the app to /Applications (optional but recommended):

```bash
cp -R src-tauri/target/release/bundle/macos/claude-desk-buddy.app /Applications/
```

Because the build is unsigned, Gatekeeper will block the first launch. Either
right-click the app → **Open** once, or clear the quarantine flag:

```bash
xattr -dr com.apple.quarantine /Applications/claude-desk-buddy.app
```

## 2. Grant the notification permission

The first time an `Error` event fires, macOS prompts to allow notifications —
click **Allow**. If you miss it: System Settings → Notifications →
claude-desk-buddy → Allow Notifications.

(There is no API to pre-request this on desktop; the OS prompt is triggered by
the first real notification from the bundled app.)

## 3. Start at login

### Simplest: Login Items
System Settings → General → Login Items → **＋** → select
`claude-desk-buddy.app`. Done — it launches every login and the listener is up.

### More control: LaunchAgent
Copy `com.tusharshukla.claude-desk-buddy.plist` (in this folder) to
`~/Library/LaunchAgents/`, then load it:

```bash
cp docs/autostart/com.tusharshukla.claude-desk-buddy.plist ~/Library/LaunchAgents/
launchctl load ~/Library/LaunchAgents/com.tusharshukla.claude-desk-buddy.plist
```

Edit the app path in the plist first if you didn't install to /Applications.
To stop autostart: `launchctl unload ~/Library/LaunchAgents/com.tusharshukla.claude-desk-buddy.plist`.

## 4. Wire it to Claude Code

See `../hooks/README.md`. The hooks POST lifecycle events to the running app.
The hook is fail-open (`-m 1 ... || true`), so it never blocks Claude Code even
if the buddy isn't running.

## 5. Verify it's live

```bash
curl -s -XPOST http://127.0.0.1:4991/event \
  -H 'content-type: application/json' -d '{"type":"Stop"}'
```
The spark should hop (happy). If `curl` connects, the listener is up.
