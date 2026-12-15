import XCTest

/// Xcode's accessibility audit on the main states of every screen, at the default text size and
/// at the largest accessibility size (AX5). Each state opens through the DEBUG demo's launch
/// arguments (UI-KIT §6), so no test taps its way there.
///
/// Text size: each launch passes `-UIPreferredContentSizeCategoryName` (Large, or
/// `UICTContentSizeCategoryAccessibilityXXXL`), so a run never depends on the size the simulator
/// was last left at. At AX5 the Dynamic Type audit has no larger size to try, so it runs only at
/// the default size, in a pass of its own after the others (it changes the text size while it
/// runs).
///
/// Only the first screen of each state is audited: what has scrolled under the navigation bar,
/// the tab bar or a bottom bar is measured against their glass, not where it rests.
///
/// What every screen lets through is `AuditException.componentsDefaults(in:)`
/// (`Support/ComponentsAuditExceptions.swift`, each with its reason); a state's own exceptions
/// are written next to it, with their reason.
@MainActor
final class ScreensAuditUITests: XCTestCase {
    private var app: XCUIApplication!

    /// True prints every issue and fails nothing (a survey).
    private static let survey = false

    enum Size: String, CaseIterable {
        case standard = "UICTContentSizeCategoryL"
        case largest = "UICTContentSizeCategoryAccessibilityXXXL"

        var label: String { self == .standard ? "default" : "AX5" }
    }

    override func setUp() async throws {
        // Both sizes are audited even after one fails, so a run lists everything at once.
        continueAfterFailure = true
        app = XCUIApplication()
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
    }

    // MARK: - Harness

    private func audit(
        _ name: String,
        _ arguments: [String],
        ready: String,
        settle: TimeInterval = 1,
        bottomChrome: BottomChrome? = nil,
        except exceptions: [AuditException] = [],
        standard standardExceptions: [AuditException] = [],
        largest largestExceptions: [AuditException] = []
    ) throws {
        for size in Size.allCases {
            app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory"] + arguments + ["-UIPreferredContentSizeCategoryName", size.rawValue]
            app.launch()
            let label = "\(name)@\(size.label)"
            guard app.descendants(matching: .any)[ready].firstMatch.waitForExistence(timeout: 25) else {
                XCTFail("\(label): \(ready) never showed")
                attach("\(label)-not-ready")
                app.terminate()
                continue
            }
            Thread.sleep(forTimeInterval: settle)
            attach(label)
            let all = AuditException.componentsDefaults(in: app) + Self.everywhere + exceptions
                + (size == .largest ? largestExceptions : standardExceptions) + behindKeyboard() + shellBarText()
                + underBottomChrome(bottomChrome)
            let others: XCUIAccessibilityAuditType = [.contrast, .elementDetection, .hitRegion, .sufficientElementDescription, .textClipped, .trait]
            try retryingSlowAudit { try app.auditScreen(label, types: others, except: all, reportOnly: Self.survey) }
            if size == .standard {
                try retryingSlowAudit { try app.auditScreen(label, types: .dynamicType, except: all, reportOnly: Self.survey) }
            }
            app.terminate()
        }
    }

    /// With the keyboard up (a screen that focuses its field on arrival, as RN's autoFocus did),
    /// the rows behind it: the audit measures them against the keys.
    private func behindKeyboard() -> [AuditException] {
        let keyboard = app.keyboards.firstMatch
        guard keyboard.exists, keyboard.frame.height > 0 else { return [] }
        // The suggestion bar sits just above the frame XCUITest reports for the keyboard.
        let top = keyboard.frame.minY - 60
        return [XCUIAccessibilityAuditType.contrast, .textClipped].map { type in
            AuditException(type, Match(minY: top), because: """
                Behind the keyboard or its suggestion bar, which this state raises on arrival: \
                the audit measures the rows under them against the keys.
                """)
        } + [
            AuditException(.sufficientElementDescription, Match(element: "", minY: top), because: """
                The system keyboard's own unlabelled cells (its suggestion bar), not the app's.
                """),
        ]
    }

    /// The words inside the Thuis toolbar's items on a tab root, each held to its item's frame on
    /// this launch and to the issue seen for it. The toolbar draws an item's label itself and
    /// hands the audit that label's text without the item's identifier (so `everywhere`'s
    /// space-switcher and account-button exceptions never meet it), and without the label's
    /// `.accessibilityHidden` (the switcher's hidden chevron is listed too).
    private func shellBarText() -> [AuditException] {
        let items: [(identifier: String, text: String, description: String, reason: String)] = [
            ("space-switcher", "My spaces", Self.partly, """
                The space switcher's title (the demo starts on My spaces), inside its navigation \
                bar item: it grows up to the bar's cap, which the audit calls partially \
                unsupported, and the switcher shows the Large Content Viewer, as every system bar \
                item does. A title that stopped growing at all ("unsupported") still fails.
                """),
            ("account-button", "SP", "Dynamic Type font sizes are", """
                The demo person's initials, which the account button draws and hides from \
                VoiceOver (the button is read as "Account, Sam Peeters"); the toolbar still hands \
                them to the audit, with the whole item's frame. In the bar they stop at 1.6 times \
                their size (on the iPhone SE they keep their size, which the audit calls \
                unsupported), with the Large Content Viewer naming the person at accessibility \
                sizes.
                """),
        ]
        return items.compactMap { item in
            let control = app.navigationBars.descendants(matching: .any).matching(identifier: item.identifier).firstMatch
            guard control.exists else { return nil }
            return AuditException(.dynamicType, Match(
                description: item.description, element: item.text, elementType: .staticText, within: control.frame
            ), because: item.reason)
        }
    }

    /// How far above the bottom chrome iOS 26's soft scroll edge effect starts to fade what scrolls
    /// under it: in the audit's screenshots of both iPhones the page and the cells begin to change
    /// colour 30–40 pt above the top of the Inventory tab's sections.
    private static let bottomEdgeEffectReach: CGFloat = 40

    /// What of the Thuis shell sits over the bottom of a state's first screen, for
    /// `underBottomChrome(_:)`. A state names it next to its test; a sheet or a cover names none,
    /// since the tab bar and its accessory stay in the tree behind it and would still set the line.
    enum BottomChrome {
        /// The tab bar and, over it, the Inventory sections in its accessory: a tab root, or a
        /// screen pushed on it.
        case tabBar
        /// As `tabBar`, with the screen's bottom bar over them, found by its button.
        case bottomBar(String)
    }

    /// Text the first screen leaves mostly inside the soft scroll edge effect over the bottom
    /// chrome, measured on this launch (`bottomChromeTop(_:)`); nothing for a state that names no
    /// chrome.
    private func underBottomChrome(_ chrome: BottomChrome?) -> [AuditException] {
        guard let chrome, let top = bottomChromeTop(chrome) else { return [] }
        return [
            AuditException(.contrast, Match(description: "Contrast failed", elementType: .staticText, mostlyBelow: top - Self.bottomEdgeEffectReach), because: """
                Text that on the first screen sits mostly in iOS 26's soft scroll edge effect \
                over the bottom chrome (a bottom bar, the Thuis shell's Inventory sections in the \
                tab bar's accessory, the tab bar), where the audit measures it faded or against \
                the glass. The accessory raises that chrome above the shared exception's fixed \
                bottom band, so a row can start above the band and still sit in the fade: the \
                item's Replace photo and the QR label's problems header (default size) pass the \
                audit once scrolled up to where nothing fades them, at 16:1 and 5.8:1 in the \
                screenshots; the last rows of the first screen at AX5 and on the iPhone SE show \
                the same fade. The chrome's own words count too, as in the shared band: the audit \
                measures them against what scrolls under their glass (the space's New container \
                over "1 item" on the iPhone SE at AX5). Text that rests mostly above the fade is \
                not covered.
                """),
        ]
    }

    /// Where `chrome` starts on this launch: the highest top of the Inventory tab's sections (the
    /// tab bar's accessory, whose first section is `tab-home`), the tab bar and, for
    /// `.bottomBar`, the bar (12 pt of BottomBar's padding above its button); nil when none of
    /// them sits in the lower half of the window (an iPad's tab bar is at the top).
    private func bottomChromeTop(_ chrome: BottomChrome) -> CGFloat? {
        let half = AuditException.componentsWindowHeight(app) / 2
        var tops = [app.buttons["tab-home"].firstMatch, app.tabBars.firstMatch]
            .filter { $0.exists }
            .map { $0.frame.minY }
        if case .bottomBar(let identifier) = chrome {
            let button = app.buttons[identifier].firstMatch
            if button.exists { tops.append(button.frame.minY - 12) }
        }
        return tops.filter { $0 > half }.min()
    }

    /// XCTest gives up on an audit that takes too long ("Audit failed to complete in time", code
    /// -56) when the build Mac is busy; that one error is tried again, twice. Issues found are
    /// reported, never retried away.
    private func retryingSlowAudit(_ run: () throws -> Void) throws {
        var attempt = 0
        while true {
            do {
                try run()
                return
            } catch let error as NSError where error.domain == "com.apple.xcode.xctest.accessibilityAudit" && error.code == -56 && attempt < 2 {
                attempt += 1
                Thread.sleep(forTimeInterval: 2)
            }
        }
    }

    private func attach(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private static func area(_ area: String, _ state: String, route: String? = nil) -> [String] {
        ["-demoArea", area, "-demoState", state] + (route.map { ["-demoRoute", $0] } ?? [])
    }

    /// The Add sheet without the keyboard it raises on arrival, so the audit sees the form
    /// rather than rows behind the keys (whose contrast it would measure against them).
    private static func add(_ state: String, _ extra: [String] = []) -> [String] {
        extra + ["-demoKeyboardDown", "YES"] + area("add", state)
    }

    // MARK: - Exceptions

    private typealias Match = AuditException.Match
    private static let partly = "Dynamic Type font sizes are partially unsupported"

    /// In every state, on top of `componentsDefaults`.
    private static let everywhere: [AuditException] = [
        AuditException(.dynamicType, Match(description: partly, element: "add-cancel"), because: """
            The Add sheet's own Cancel is a stock toolbar button: the navigation bar caps its \
            items and shows the Large Content Viewer, as every system bar does.
            """),
        AuditException(.dynamicType, Match(description: partly, element: "space-switcher"), because: """
            The Thuis toolbar's space switcher is a navigation bar item: the bar caps its items \
            and the switcher shows the Large Content Viewer, as every system bar item does.
            """),
        AuditException(.dynamicType, Match(description: partly, element: "account-button"), because: """
            The Thuis toolbar's initials are a navigation bar item, capped at 1.6 times their \
            size, with the Large Content Viewer naming the person at accessibility sizes.
            """),
    ]

    /// The head of a space or container screen: its crumb and type line stop at AX1 (RN label
    /// and meta maxScale 2.0, 08 §6) and its QR entry at the button cap (1.6 → .xxxLarge), so
    /// the contents start on the first screen at AX5 (UI-KIT §6.8).
    private static func headCap(_ labels: [String]) -> [AuditException] {
        labels.map { label in
            AuditException(.dynamicType, Match(description: partly, element: label), because: """
                A detail screen's head stops at RN's caps for its roles (label and meta 2.0 → \
                AX1, button 1.6 → .xxxLarge; 08 §6), so the contents start on the first screen \
                at AX5.
                """)
        }
    }

    /// Text that at AX5 runs on past the bottom of the first screen, under the tab bar.
    private static func underTabBar(_ labelPrefix: String) -> AuditException {
        AuditException(.contrast, Match(description: "Contrast failed", labelPrefix: labelPrefix), because: """
            At AX5 this text runs on under the tab bar at the bottom of the first screen (its \
            frame ends past the window), where the audit measures it against the bar's glass \
            and scroll edge effect; it passes where it rests, at the default size.
            """)
    }

    /// A row that at AX5 runs on to the bottom edge of a sheet on the first screen.
    private static func atBottomEdge(_ labelPrefix: String) -> AuditException {
        AuditException(.contrast, Match(description: "Contrast failed", labelPrefix: labelPrefix), because: """
            At AX5 this row runs on to the bottom edge of the sheet on the first screen, under \
            the system's soft scroll edge effect there, where the audit measures it faded; it \
            passes where it rests, at the default size.
            """)
    }

    /// A row that at AX5 sits behind the screen's bottom bar on the first screen.
    private static func underBottomBar(_ label: String) -> AuditException {
        AuditException(.contrast, Match(description: "Contrast failed", element: label), because: """
            At AX5 this row sits behind the bottom bar on the first screen (the content scrolls \
            under the iOS 26 bar), where the audit measures it against the bar's glass and scroll \
            edge effect; it passes where it rests, at the default size.
            """)
    }

    /// A camera notice's words and buttons: white on the panel's dark tinted Liquid Glass.
    private static func cameraPanel(_ labelPrefixes: [String]) -> [AuditException] {
        labelPrefixes.map { prefix in
            AuditException(.contrast, Match(description: "Contrast failed", labelPrefix: prefix), because: """
                White text on a camera notice (CameraPanel: Liquid Glass tinted with RN's 62 % \
                camera chip over the picture). The audit's own screenshots of these states \
                measure 15–17:1 for the words and 9.7:1 on a button's fill; its sample of the \
                glass disagrees. With the glass swapped for a solid fill of the colour sampled \
                from it, the same words pass (an experiment on the iPhone SE, where it also \
                fails them over a black picture). At AX5 the words also scroll within 30 % of \
                the window.
                """)
        }
    }

    /// A camera pill's words at AX5, where its AX1 cap takes them to two lines or more: white
    /// on the pill's dark Liquid Glass.
    private static func pillOnGlass(_ match: Match) -> AuditException {
        AuditException(.contrast, match, because: """
            At its AX1 cap this camera pill takes two lines or more, and on the iPhone SE the \
            audit fails its words on the pill's Liquid Glass. In the audit's screenshots they \
            are white on the dark glass, 15–17:1. Drawn on a solid fill of the colour sampled \
            from the glass, in the same shape, the screenshot inside the words' frame is the \
            same (the pill's rounded-off corners and the place pill's tape included), and the \
            audit passes them every time (an experiment on the iPhone SE): it is the audit's \
            reading of the glass, not what is drawn. On the iPhone 17 Pro the same pills pass.
            """)
    }

    /// The capture camera's notices, which stop with its chrome at AX1 and lower when both are
    /// up on a short phone.
    private static func captureNoticeCap(_ labelPrefixes: [String]) -> [AuditException] {
        labelPrefixes.map { prefix in
            AuditException(.dynamicType, Match(description: partly, labelPrefix: prefix, elementType: .staticText), because: """
                The capture camera's notices are pinned over the picture with the rest of its \
                chrome, whose text stops at AX1 (RN camera text maxScale 2.0, 08 §6); with both \
                notices up on a phone shorter than 800 pt they stop at .xLarge from AX1 up \
                (CaptureCameraView.isCrowded), so both fit whole above the controls. The audit \
                reports each of that chrome's texts as partially unsupported on both iPhones; \
                on the iPhone SE the first notice starts above the shared 38 % line.
                """)
        }
    }

    /// A label whose copy ends in an ellipsis (an action that opens something).
    private static func endsInEllipsis(_ label: String) -> AuditException {
        AuditException(.textClipped, Match(element: label), because: """
            The copy itself ends in an ellipsis (RN's wording for an action that opens \
            something), which the audit takes for cut text; the screenshot of this state shows \
            the label whole.
            """)
    }

    /// A pinned notice longer than its share of the height at AX5.
    private static func pinnedNoticeScrolls(_ labelPrefix: String) -> AuditException {
        AuditException(.contrast, Match(description: "Contrast failed", labelPrefix: labelPrefix), because: """
            At AX5 a pinned notice takes at most 40 % of the height and scrolls within it \
            (`.pinnedNotice`, UI-KIT §2): its words run under that scroll view's bottom edge \
            effect, where the audit measures the faded edge. The same words pass at the default \
            size.
            """)
    }

    /// The camera's pinned chrome over the picture stops at AX1 (RN meta maxScale 2.0, 08 §6):
    /// the capture screen's "Into" pill.
    private static func cameraPill(_ labels: [String]) -> [AuditException] {
        labels.map { label in
            AuditException(.dynamicType, Match(description: partly, element: label), because: """
                The capture screen's Into pill is pinned over the picture and stops at AX1 (RN \
                meta maxScale 2.0, 08 §6), so two lines never cut the place's name.
                """)
        }
    }

    // MARK: - Home, Spaces, Drop zone

    func testHome() throws {
        try audit("home", [], ready: "drop-zone-card", settle: 2, bottomChrome: .tabBar, standard: [
            AuditException(.textClipped, Match(description: "Text clipped", element: "Kept on this phone", elementType: .staticText), because: """
                The where line under the title (build 18's words, true of the demo's inventory in \
                memory on the phone), one line in the caption role with its 0.1 pt tracking. On \
                the iPhone SE at the default size the audit reports it clipped, yet in its own \
                screenshot every glyph sits at least 1 pt inside the frame it names (118 × 16 \
                pt). The same words in the same font without the tracking pass there, beside the \
                glyph or alone, and with it a wider frame changes nothing; on the iPhone 17 Pro \
                they pass as they are. At AX5 the line wraps and passes on both phones, so this \
                holds at the default size only.
                """),
        ])
    }

    func testHomeSearch() throws {
        try audit("homeSearch", Self.area("home", "search"), ready: "screen-home", settle: 3, bottomChrome: .tabBar, except: [
            AuditException(.contrast, Match(description: "Contrast failed", element: "AA batteries"), because: """
                The matched word sits on the search highlight (HighlightedText on SearchMark): \
                black on light yellow, 16.6:1 in the AX5 screenshot of this state; the audit \
                sometimes measures the words against the highlight's edge.
                """),
        ])
    }

    func testSpaces() throws {
        try audit("spaces", ["-demoTab", "spaces"], ready: "spaces-create", settle: 2, bottomChrome: .tabBar, largest: [
            AuditException(.contrast, Match(description: "Contrast failed", element: "3 containers and 4 items", elementType: .staticText), because: """
                At AX5 the first space's counts take four lines on the first screen and the last \
                runs on under the Inventory sections over the tab bar; the audit measures the \
                whole text against that glass and the soft scroll edge effect above it. Most of \
                the text rests above the fade, so `underBottomChrome` does not cover it. Scrolled \
                up to where nothing fades it, the same text passes (the stock secondary colour on \
                the page).
                """),
        ])
    }

    func testDropZone() throws {
        try audit("dropZone", ["-demoTab", "dropZone"], ready: "drop-zone-search", settle: 2, bottomChrome: .tabBar)
    }

    // MARK: - Onboarding

    func testOnboarding() throws {
        try audit("onboarding", ["-demoOnboarding", "YES"], ready: "onboarding-start")
    }

    // MARK: - Labels

    func testScanCamera() throws {
        try audit("scanCamera", Self.area("labels", "camera"), ready: "scan-type-code", largest: Self.cameraPanel([
            "Point the camera at the label on a box.", "Type a code instead",
        ]))
    }

    func testScanFailed() throws {
        try audit("scanFailed", Self.area("labels", "scanFailed"), ready: "scan-try-again", except: Self.cameraPanel([
            "Type a code instead",
            // On the iPhone SE the offline words fail at the default size too: 16.7:1 in the
            // audit's own element screenshot, and they pass on a solid fill.
            "Check the internet connection",
        ]), largest: Self.cameraPanel([
            "The home server did not answer", "Check the internet connection",
        ]))
    }

    func testScanCodeList() throws {
        try audit("scanCodeList", Self.area("labels", "codeList"), ready: "scan-back-to-camera", settle: 2, except: [
            AuditException(.dynamicType, Match(description: Self.partly, element: "Back to the camera"), because: """
                "Back to the camera" is pinned above the list, outside its scroll view, and stops \
                at AX1 (RN banner and pinned text maxScale 2.0, 08 §6).
                """),
        ], largest: [
            AuditException(.contrast, Match(description: "Contrast failed", element: "Back to the camera"), because: """
                Ink on the page (15:1), pinned right under the navigation bar: at AX5 the bar's \
                search field and scroll edge effect reach over it, and the audit measures it \
                against them.
                """),
        ])
    }

    func testLabelUnlinked() throws {
        try audit("labelUnlinked", ["-demoRoute", "label"], ready: "screen-label", settle: 2, bottomChrome: .tabBar, largest: [
            Self.pinnedNoticeScrolls("This label is not linked to a container yet."),
            AuditException(.contrast, Match(description: "Contrast failed", labelPattern: AuditException.componentsShortCodePattern, elementType: .staticText), because: """
                The first row's code tape at AX5 on the iPhone 17 Pro ("BAG-5WTD" at 84,673, just \
                above the fade over the Inventory sections): ink on the yellow tape, 12.1:1 in the \
                audit's own element screenshot. In six runs of this test the screenshots were the \
                same pixel for pixel, and the audit reported the tape in three of them, so it is \
                the audit's reading that varies, not what is drawn.
                """),
        ])
    }

    func testQrLabel() throws {
        try audit("qrLabel", ["-demoRoute", "qrLabel:Tool_chest"], ready: "qr-card", bottomChrome: .tabBar, largest: [
            Self.underTabBar("Print this and stick it on the container."),
        ])
    }

    func testStickerNotOurs() throws {
        try audit("stickerNotOurs", Self.area("labels", "stickerNotOurs"), ready: "link-close", settle: 4, largest: Self.cameraPanel([
            "That code was not made by this app.",
        ]) + [
            Self.pillOnGlass(Match(description: "Contrast failed", element: "camera-pill", labelPrefix: "Scan the sticker for ", elementType: .staticText)),
        ])
    }

    // MARK: - Places

    func testSpace() throws {
        try audit("space", ["-demoTab", "spaces", "-demoRoute", "space:Garage"], ready: "containers-create", bottomChrome: .bottomBar("containers-create"), except: Self.headCap(["3 containers and 4 items"]) + [
            AuditException(.contrast, Match(description: "Contrast failed", element: "3 containers and 4 items"), because: """
                The counts are reported with their whole row's frame (x 16, 370 × 88 pt: the \
                space tile included), so the audit sometimes samples the tile's tint; the words \
                are the stock secondary colour on the page beside the tile (screenshots of this \
                state at both sizes).
                """),
        ])
    }

    func testContainer() throws {
        try audit("container", ["-demoRoute", "container:Tool_chest"], ready: "items-add", bottomChrome: .bottomBar("items-add"), except: Self.headCap(["Garage", "Cabinet · 2 items", "QR label"]))
    }

    func testSpaceNew() throws {
        try audit("spaceNew", ["-demoRoute", "spaceNew"], ready: "space-create-custom", except: [
            AuditException(.contrast, Match(description: "Contrast failed", element: "Quick add"), because: """
                The first heading sits right under the sheet's navigation bar, inside the bar's \
                scroll edge effect, where the audit measures it; it is primary text on the page \
                (the iPhone SE screenshot of this sheet shows it black on the grouped background).
                """),
        ], largest: [Self.underBottomBar("Your own")])
    }

    func testContainerEdit() throws {
        try audit("containerEdit", ["-demoRoute", "containerEdit:Tool_chest"], ready: "container-save")
    }

    // MARK: - Item

    func testItem() throws {
        try audit("item", ["-demoRoute", "item:Cordless_drill"], ready: "item-title", bottomChrome: .tabBar, except: [
            AuditException(.textClipped, Match(element: "Edit details"), because: """
                Shown whole (the screenshot of this state); on the first screen it sits just \
                above the tab bar, inside the bar's scroll edge effect, where the audit reports \
                it as clipped.
                """),
        ])
    }

    func testItemEdit() throws {
        try audit("itemEdit", ["-demoRoute", "itemEdit:Cordless_drill"], ready: "item-save-changes")
    }

    func testMove() throws {
        try audit("move", ["-demoRoute", "move:Cordless_drill"], ready: "screen-move", settle: 2)
    }

    func testPhoto() throws {
        try audit("photo", ["-demoRoute", "photo:Cordless_drill"], ready: "photo-image")
    }

    // MARK: - Add

    func testAdd() throws {
        try audit("add", Self.add("empty"), ready: "item-save", settle: 1.5, except: [Self.endsInEllipsis("Snap several at once…")])
    }

    func testAddSaveProblemOffline() throws {
        try audit(
            "addOffline",
            Self.add("saveProblemOffline"),
            ready: "add-save-problem",
            settle: 3,
            except: ["The home server did not answer", "It was not saved."].map { prefix in
                AuditException(.dynamicType, Match(description: Self.partly, labelPrefix: prefix), because: """
                    The save notice is pinned above the form and stops at AX1 (RN banner text \
                    maxScale 2.0, 08 §6), so the form keeps room.
                    """)
            },
            largest: [Self.pinnedNoticeScrolls("It was not saved.")]
        )
    }

    func testAddPlace() throws {
        try audit("addPlace", Self.add("place"), ready: "add-back", settle: 2, largest: [
            Self.atBottomEdge("New container in Attic…"),
        ])
    }

    // MARK: - Capture

    func testCapture() throws {
        try audit("capture", Self.area("capture", "single"), ready: "capture-shutter", settle: 1.5, except: Self.cameraPill(["Garage › Tool chest"]), largest: [
            Self.pillOnGlass(Match(description: "Contrast failed", element: "Garage › Tool chest", elementType: .staticText)),
        ])
    }

    func testCaptureNotices() throws {
        try audit(
            "captureNotices",
            Self.area("capture", "notices"),
            ready: "capture-dropped",
            settle: 3,
            except: Self.cameraPanel(["The camera did not take the photo.", "1 photo could not be saved."])
                + Self.cameraPill(["Into the drop zone"])
                + Self.captureNoticeCap(["The camera did not take the photo.", "1 photo could not be saved."]),
            largest: [
                Self.pillOnGlass(Match(description: "Contrast failed", element: "Into the drop zone", elementType: .staticText)),
            ]
        )
    }

    func testReview() throws {
        // The rows land a few seconds after the screen (the demo saves the set first); the audit
        // waits for the title that counts all three, then for their fade in. Not for the last
        // row: at AX5 on the iPhone SE it lies below the first screen, where the list never
        // builds it.
        try audit("review", Self.area("capture", "reviewNamed"), ready: "3 saved to the drop zone", settle: 2, largest: [
            Self.underBottomBar("Tape measure"),
        ])
    }
}
