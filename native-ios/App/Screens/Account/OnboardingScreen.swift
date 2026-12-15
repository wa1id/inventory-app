import SwiftUI
import InventoryAppModels
import InventoryStrings

/// Onboarding (RN app/onboarding.tsx; 06 §11) as Thuis has it (inventory.md, "Screens that
/// change"): the root while onboarding is pending, never dismissible. One Welcome step lists the
/// server, the copy on this phone, Quick Snap and labels, and offers Start. Finishing calls
/// `app.onboarding.complete()`, which flips the gate to the main shell by itself (no navigation
/// call). Build 18's Join step, "Use this phone on its own" and "You are in" went with the
/// household.
///
/// The content keeps to a readable column of 480 pt on iPad.
struct OnboardingScreen: View {
    @Environment(AppContainer.self) private var app
    @State private var flow: OnboardingFlowModel?

    var body: some View {
        NavigationStack {
            if let flow {
                OnboardingWelcomeStep(flow: flow)
                    .toolbar(.hidden, for: .navigationBar)
            } else {
                // Never an empty view: SwiftUI does not run onAppear on one.
                Color(uiColor: .systemBackground)
                    .ignoresSafeArea()
                    .toolbar(.hidden, for: .navigationBar)
            }
        }
        .accessibilityIdentifier("screen-onboarding")
        .onAppear {
            guard flow == nil else { return }
            flow = app.makeOnboardingFlow()
        }
    }
}

/// Welcome (RN `Welcome`): the mark, the title, the four things to know, and Start.
private struct OnboardingWelcomeStep: View {
    let flow: OnboardingFlowModel

    /// The server, the copy on this phone, Quick Snap, labels.
    private static let glyphs: [Glyph] = [.server, .phone, .camera, .qr]

    var body: some View {
        ScreenFrame(.detail, banner: false, background: .plain) {
            OnboardingCentredScroll {
                VStack(alignment: .leading, spacing: 24) {
                    VStack(alignment: .leading, spacing: 12) {
                        BrandMark(size: .large)
                        Text(verbatim: L10n.Inventory.tabTitle)
                            .textRole(.section)
                            .fontWeight(.heavy)
                    }
                    Text(verbatim: L10n.Onboarding.title)
                        .textRole(.display, header: true)
                        .fixedSize(horizontal: false, vertical: true)
                    VStack(alignment: .leading, spacing: 16) {
                        ForEach(Array(OnboardingFlowModel.thuisFacts.enumerated()), id: \.offset) { index, fact in
                            HStack(alignment: .firstTextBaseline, spacing: 12) {
                                Image(glyph: Self.glyphs.indices.contains(index) ? Self.glyphs[index] : .info)
                                    .font(.title3)
                                    // An inline icon grows with the text only so far (RN `inlineIconSize`).
                                    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                                    .frame(minWidth: 28)
                                    .accessibilityHidden(true)
                                Text(verbatim: fact)
                                    .textRole(.body)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                }
            }
        } bottomBar: {
            OnboardingActions {
                LoadingButton(label: L10n.Onboarding.start, fullWidth: true, identifier: "onboarding-start") {
                    flow.start()
                }
            }
        }
    }
}

/// A step's content, centred in the column while it fits and scrolling once it does not
/// (Dynamic Type at its largest), so the buttons below are never pushed away.
private struct OnboardingCentredScroll<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                content
                    .padding(.horizontal, 16)
                    .padding(.vertical, 32)
                    .frame(maxWidth: OnboardingLayout.columnWidth, alignment: .leading)
                    .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
            // Text scrolled under the buttons stays out of the way of the quiet one.
            .scrollEdgeEffectStyle(.hard, for: .bottom)
        }
    }
}

/// The step's buttons (RN `actions`), pinned under the content in the frame's bottom bar.
private struct OnboardingActions<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(spacing: 8) {
            content
        }
        // Pinned, so its text grows only to AX1 (as the offline line's and the camera's
        // pinned controls do; RN capped button text lower still, at 1.6, 08 §6): past it the two
        // stacked buttons took nearly half an iPhone SE at AX5. The step's own text above keeps
        // growing, and scrolls.
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        // Its full height at the largest text sizes, so no label is cut short; the step's
        // content scrolls behind it instead.
        .fixedSize(horizontal: false, vertical: true)
        .buttonSizing(.flexible)
        .controlSize(.large)
        .frame(maxWidth: OnboardingLayout.columnWidth)
        .padding(.horizontal, 16)
        .padding(.top, 12)
        .padding(.bottom, 12)
        .frame(maxWidth: .infinity)
    }
}

/// RN `MAX_WIDTH`: onboarding fits a phone; on an iPad it stays a readable column.
private enum OnboardingLayout {
    static let columnWidth: CGFloat = 480
}

#if DEBUG
#Preview("Welcome") {
    ShellPreviewHost(seed: false, onboardingCompleted: false) { OnboardingScreen() }
}
#endif
