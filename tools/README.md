# tools/

## uidrive — drive the running app for screenshot tours

egui ignores synthetic clicks from AppleScript/System Events (no cursor-move event
precedes them), so driven UI captures use CGEvent directly.

```bash
swiftc -O -o /tmp/uidrive tools/uidrive.swift
/tmp/uidrive click X Y            # move + click (screen points, not pixels)
/tmp/uidrive dblclick X Y | shiftclick X Y | drag X1 Y1 X2 Y2 | scroll X Y DY | key KEYCODE [cmd|shift]
/tmp/uidrive type "some text"     # unicode key events, layout-independent
screencapture -T 2 -x shot.png    # capture 2 s later
```

Requirements: the terminal host app (Terminal / VS Code) needs **Accessibility** and
**Screen Recording** in System Settings → Privacy & Security. Retina point = pixel / 2.
Used by the 007 acceptance tour (`specs/007-ui-overhaul-tasks.md` T4.3 / T4.5).

`type` (007-T4.5) exists for the one thing clicks can't reach: a native
**NSOpenPanel**. `+ Add layer ▾ → Image…` opens one, and §11.2's tour starts
by adding an image. Note that macOS's ⌘⇧G "Go to folder" sheet autocompletes
as you type and will swallow the tail of a long path — the tour navigates with
the panel's sidebar (`Downloads`) and a `dblclick` on the row instead, which is
what a person does anyway.

## uidrive-focused.sh — the house tool for driven captures

`uidrive` posts a raw CGEvent at a screen point; it has no idea which app that
point belongs to. If focus drifts between "the app is frontmost" and "the
event actually posts" (another window steals focus — a notification, a
previous `osascript` call still settling, Spotlight, …), the click or key can
land on the wrong window and the capture silently shows the wrong thing
(T3.1's driven-capture report). `uidrive-focused.sh` wraps every action with a
before/after frontmost check by pid:

```bash
swiftc -O -o /tmp/uidrive tools/uidrive.swift    # once per checkout
pid=$(pgrep -x rmap)
tools/uidrive-focused.sh "$pid" click 400 300
tools/uidrive-focused.sh "$pid" key 53           # Escape
screencapture -T 2 -x shot.png
```

It re-asserts `rmap` as frontmost (`osascript ... set frontmost of (first
process whose unix id is $pid) to true`) immediately before the action, runs
`uidrive` unchanged, then re-checks frontmost immediately after; a mismatch
either way prints a `WARNING` to stderr (and a non-zero exit on the after
check) instead of letting a bad capture pass silently. Use this instead of
calling `/tmp/uidrive` directly for anything that feeds a screenshot —
`specs/007-ui-overhaul-tasks.md` T4.3's driven tour and T4.5's acceptance
tour both go through it.
