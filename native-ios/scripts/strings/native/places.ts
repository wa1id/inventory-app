/**
 * Native-only copy for the places area (spaces and containers). generate.mjs
 * merges this tree into the strings.ts tree, so `spaceForm.presetNames.garage`
 * becomes `L10n.SpaceForm.PresetNames.garage`. Never copy these into
 * src/i18n/strings.ts (DECISIONS U9); see native-ios/scripts/strings/README.md.
 */
import { plural, sentenceList } from '@/i18n/format';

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

  /**
   * Rooms are Locations in Thuis (docs/thuis/inventory.md, "Words"): build 18's "space" now
   * means a Thuis space, so every room string says location. These replace build 18's
   * `tabs.spaces`, `spaces.*`, `spaceForm.*` and the other room strings on screen (strings.ts
   * is the React Native app's and stays as it is).
   */
  locations: {
    tab: 'Locations',
    title: 'Locations',
    count: (spaces: number) => plural(spaces, 'location', 'locations'),
    summary: (spaces: number, containers: number, items: number) =>
      `${sentenceList([
        plural(spaces, 'location', 'locations'),
        plural(containers, 'container', 'containers'),
        plural(items, 'item', 'items'),
      ])}.`,
    newLocation: 'New location',
    opens: 'Opens the location',
    crumbA11y: (space: string) => `In ${space}. Opens the location.`,
    label: 'Location',
    pickerFilter: 'Container, location or code',
    pickerNoneBody: 'Make one in a location first.',
    pickerNoneAction: 'New location…',
    searchPlaces: 'Locations and containers',
    searchNoneBody: 'Try fewer letters, the name of a location or container, or the code written on a box label, like BOX-7K2M.',
    elsewhereHint: 'Shows every location and container',
    /** A gone location or container's way back (build 18's `common.goToSpaces`). */
    goTo: 'Go to Locations',
    /** A location's empty state (build 18's `spaces.noContainers.body`). */
    noContainersBody: 'Containers are the boxes, drawers and shelves in this location. Add the first one, then put items in it.',
    /** Build 18's `errors.gone.space`. */
    gone: 'This location is not in the household any more',
    /** A quick-add preset's VoiceOver label (build 18's `spaceForm.presetA11y`). */
    presetA11y: (name: string) => `${name}. Creates the location straight away.`,
    start: {
      title: 'Start with a location',
      body: 'A location is a room or area where you keep things, like a garage, a loft or a kitchen.',
      action: 'Create your first location',
    },
    form: {
      newTitle: 'New location',
      editTitle: 'Edit location',
      nameRequired: 'Give the location a name.',
      previewLabel: 'In Locations it looks like this',
      previewNew: 'New location',
      create: 'Create location',
      delete: 'Delete location…',
      deleteEmpty: 'This location is empty.',
    },
  },
};
