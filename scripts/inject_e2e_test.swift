import AppKit
import CoreGraphics
import Foundation

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)

func fireHotkey() {
    let src = CGEventSource(stateID: .hidSystemState)
    let flags: CGEventFlags = [.maskControl, .maskAlternate]
    let down = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: true)
    let up   = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: false)
    down?.flags = flags
    up?.flags = flags
    down?.post(tap: .cghidEventTap)
    usleep(120_000)
    up?.post(tap: .cghidEventTap)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
    fireHotkey()
    print(">>> fired at \(Date())")
}
DispatchQueue.main.asyncAfter(deadline: .now() + 1.6) {
    exit(0)
}
app.run()