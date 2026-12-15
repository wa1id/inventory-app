import XCTest

extension XCUIApplication {
    /// Scrolls `list` the way a person looking for a row does, part of a screen at a time, until
    /// `target` is drawn and wholly in sight, so a tap at its centre lands on it.
    ///
    /// A list draws only the rows near the screen: on a short phone (the iPhone SE), or in the
    /// iPad's form sheet with the keyboard up, a row further down does not exist until it is
    /// scrolled to, and a row at the bottom edge can sit under pinned chrome, where a tap lands
    /// on the chrome instead. In sight means inside the list's frame and clear of the keyboard,
    /// of the navigation bars over the list and of `covers` (pinned chrome drawn over the list:
    /// a bottom bar, the tab bars, a bottom search field), and above `bottom` when given.
    ///
    /// Drags towards the end while the target is not drawn or sits low, back while it sits high,
    /// and turns back once a drag no longer moves the list (its end). Each drag stops before
    /// lifting, so the list does not fling past the row. Returns whether the target is in sight.
    @discardableResult
    func scrollIntoSight(
        _ target: XCUIElement,
        in list: XCUIElement,
        clearOf covers: [XCUIElement] = [],
        above bottom: CGFloat? = nil,
        drags: Int = 12
    ) -> Bool {
        var forward = true
        var turns = 0
        for _ in 0...drags {
            let area = sightArea(of: list, clearOf: covers, above: bottom)
            guard area.height > 40 else { return false }
            if target.exists {
                let frame = target.frame
                let fits = frame.height <= area.height
                    ? frame.minY >= area.minY && frame.maxY <= area.maxY
                    : area.contains(CGPoint(x: area.midX, y: frame.midY))
                if fits, target.isHittable { return true }
                forward = frame.midY >= area.midY
            }
            let before = listMarker(list)
            let from = coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: area.midX, dy: area.minY + area.height * (forward ? 0.7 : 0.3)))
            let to = coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: area.midX, dy: area.minY + area.height * (forward ? 0.3 : 0.7)))
            from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.2)
            if listMarker(list) == before, !target.exists {
                // The end of the list (or its start) without the target: look the other way, once.
                if turns > 0 { return false }
                turns += 1
                forward.toggle()
            }
        }
        return false
    }

    /// The part of `list` a person sees: its frame within the window, under the navigation bars
    /// and chrome above it, above the keyboard and chrome below it.
    private func sightArea(of list: XCUIElement, clearOf covers: [XCUIElement], above bottom: CGFloat?) -> CGRect {
        var area = list.frame.intersection(windows.firstMatch.frame)
        let keyboard = keyboards.firstMatch
        let bars = navigationBars.allElementsBoundByIndex
        for cover in covers + bars + (keyboard.exists ? [keyboard] : []) where cover.exists {
            let frame = cover.frame
            guard frame.intersects(area) else { continue }
            if frame.midY < area.midY {
                area = CGRect(x: area.minX, y: frame.maxY, width: area.width, height: max(0, area.maxY - frame.maxY))
            } else {
                area = CGRect(x: area.minX, y: area.minY, width: area.width, height: max(0, frame.minY - area.minY))
            }
        }
        if let bottom, bottom < area.maxY {
            area.size.height = max(0, bottom - area.minY)
        }
        return area
    }

    /// Where the list's first drawn row is: unchanged after a drag only when the list did not move.
    private func listMarker(_ list: XCUIElement) -> String {
        let cell = list.cells.firstMatch
        guard cell.exists else { return "\(list.frame)" }
        return "\(cell.identifier) \(cell.frame)"
    }
}
