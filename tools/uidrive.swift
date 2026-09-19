import Foundation
import CoreGraphics
// usage: uidrive click X Y | dblclick X Y | shiftclick X Y | drag X1 Y1 X2 Y2 | move X Y | scroll X Y DY | key KEYCODE [cmd|shift]
func post(_ e: CGEvent?) { e?.post(tap: .cghidEventTap); usleep(40_000) }
func move(_ p: CGPoint) { post(CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)) }
func down(_ p: CGPoint, _ flags: CGEventFlags = []) { let e = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left); e?.flags = flags; post(e) }
func up(_ p: CGPoint, _ flags: CGEventFlags = []) { let e = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left); e?.flags = flags; post(e) }
let a = CommandLine.arguments
func pt(_ i: Int) -> CGPoint { CGPoint(x: Double(a[i])!, y: Double(a[i+1])!) }
switch a[1] {
case "move": move(pt(2))
case "click": let p = pt(2); move(p); usleep(80_000); down(p); up(p)
case "shiftclick": let p = pt(2); move(p); usleep(80_000); down(p, .maskShift); up(p, .maskShift)
case "dblclick": let p = pt(2); move(p); usleep(80_000); down(p); up(p); usleep(60_000)
  let d = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left); d?.setIntegerValueField(.mouseEventClickState, value: 2); post(d)
  let u = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left); u?.setIntegerValueField(.mouseEventClickState, value: 2); post(u)
case "drag": let p1 = pt(2), p2 = pt(4); move(p1); usleep(80_000); down(p1)
  for i in 1...12 { let t = Double(i)/12; let p = CGPoint(x: p1.x+(p2.x-p1.x)*t, y: p1.y+(p2.y-p1.y)*t); post(CGEvent(mouseEventSource: nil, mouseType: .leftMouseDragged, mouseCursorPosition: p, mouseButton: .left)) }
  up(p2)
case "scroll": let p = pt(2); move(p); usleep(80_000); post(CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: Int32(a[4])!, wheel2: 0, wheel3: 0))
case "key": let code = CGKeyCode(UInt16(a[2])!); var f: CGEventFlags = []; if a.count > 3 { if a[3].contains("cmd") { f.insert(.maskCommand) }; if a[3].contains("shift") { f.insert(.maskShift) } }
  let d = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true); d?.flags = f; post(d); let u = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false); u?.flags = f; post(u)
default: print("bad cmd")
}
