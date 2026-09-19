# tools/

## uidrive — drive the running app for screenshot tours

egui ignores synthetic clicks from AppleScript/System Events (no cursor-move event
precedes them), so driven UI captures use CGEvent directly.

```bash
swiftc -O -o /tmp/uidrive tools/uidrive.swift
/tmp/uidrive click X Y            # move + click (screen points, not pixels)
/tmp/uidrive dblclick X Y | shiftclick X Y | drag X1 Y1 X2 Y2 | scroll X Y DY | key KEYCODE [cmd|shift]
screencapture -T 2 -x shot.png    # capture 2 s later
```

Requirements: the terminal host app (Terminal / VS Code) needs **Accessibility** and
**Screen Recording** in System Settings → Privacy & Security. Retina point = pixel / 2.
Used by the 007 acceptance tour (`specs/007-ui-overhaul-tasks.md` T4.3 / T4.5).
