/**
 * Native-only copy for the item area: replacing an item's photo from its screen,
 * which RN never offered (05 C6). generate.mjs merges this tree into the
 * strings.ts tree, so `item.photoChange.replace` becomes
 * `L10n.Item.PhotoChange.replace`. Never copy these into src/i18n/strings.ts
 * (DECISIONS U9); see native-ios/scripts/strings/README.md.
 */
export const strings = {
  item: {
    photoChange: {
      /** The item screen's row that opens the camera for a new photo of an item that has one. */
      replace: 'Replace photo',
      /** The same row for an item without a photo. */
      add: 'Add photo',
      /** Toast once the new photo is saved over the old one. */
      replaced: 'Photo replaced.',
      /** Toast once a photo is saved on an item that had none. */
      added: 'Photo added.',
      /** Error toast: the new photo was not saved because the phone is offline. */
      failedOffline: 'The photo was not saved. Check the connection and try again.',
      /** Error toast: the new photo was not saved for another reason. */
      failed: 'The photo was not saved. Try again.',
    },
  },
};
