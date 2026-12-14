/**
 * Native-only copy for the places area (spaces and containers). generate.mjs
 * merges this tree into the strings.ts tree, so `spaceForm.presetNames.garage`
 * becomes `L10n.SpaceForm.PresetNames.garage`. Never copy these into
 * src/i18n/strings.ts (DECISIONS U9); see native-ios/scripts/strings/README.md.
 */
export const strings = {
  spaceForm: {
    /**
     * The one-tap spaces under "Quick add" (SpacePalette.presets). The name
     * becomes the stored name of the space, in the language the phone was in
     * when it was made. RN kept these as English literals in src/ui/theme.ts.
     */
    presetNames: {
      garage: 'Garage',
      wardrobe: 'Wardrobe',
      loft: 'Loft',
      cellar: 'Cellar',
    } as Record<string, string>,
  },
};
