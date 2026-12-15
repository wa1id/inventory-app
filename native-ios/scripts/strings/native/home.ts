/**
 * Native-only copy for the home area (Home, Spaces, Drop zone): states only the
 * native app has. generate.mjs merges this tree into the strings.ts tree, so
 * `search.corrected.showing` becomes `L10n.Search.Corrected.showing`. Never copy
 * these into src/i18n/strings.ts (DECISIONS U9); see native-ios/scripts/strings/README.md.
 */
import { plural } from '@/i18n/format';

export const strings = {
  home: {
    dropZone: {
      /**
       * Under the drop-zone card's count when one item waits. strings.ts
       * `home.dropZone.body` ("Give them a home…") is the line for more than
       * one; HomeDropZoneCardText chooses between the two by the count.
       */
      bodyOne: 'Give it a home when you have a moment.',
    },
  },
  search: {
    /**
     * The second line of a space among the search results. The repository and
     * the home server write that line in English; the app reads the counts back
     * out of it and says them in the phone's language (PlaceRowText.hitSubtitle).
     */
    spaceSubtitle: (containers: number, items: number) =>
      `${plural(containers, 'container', 'containers')} · ${plural(items, 'item', 'items')}`,
    /** The second line of a container among the search results: its space, its label code, what it holds. */
    containerSubtitle: (space: string, code: string, items: number) =>
      `${space} · ${code} · ${plural(items, 'item', 'items')}`,
    /**
     * A search found nothing, so its misspelt or unknown words were corrected
     * against the words the inventory itself uses, and the corrected search is
     * shown instead. Above the results, and spoken before the results summary.
     */
    corrected: {
      showing: (typed: string, shown: string) => `No results for “${typed}”. Showing “${shown}” instead.`,
    },
  },
};
