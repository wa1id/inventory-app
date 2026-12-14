// TEMPORARY, owner: core. Returns has no feature in this build yet: no Returns tab, and a label
// file opened in Thuis gets "Return labels aren't turned on for you." Returns deletes this file
// in the commit that adds its own `ReturnsFeatureEntry` in App/Screens/Returns/ (README, "Today's
// shell"; core.md, "How a feature plugs in").

@MainActor
enum ReturnsFeatureEntry {
    static var entry: ThuisFeatureEntry? { nil }
}
