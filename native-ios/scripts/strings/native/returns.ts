/**
 * Native-only copy for Thuis, area returns: cases, money, drop-off, refunds, print, shops, reminders, returns problems
 * (native-ios/docs/thuis/README.md, "Strings"). Everything goes under the one top-level group
 * `returns`, so `returns.x.y` becomes `L10n.Returns.X.y`; the Dutch is in
 * locales/nl.ts under the same group, between this area's markers. Owner: returns.
 */
export const strings = {
  returns: {
    /** The Returns tab's title when the server has not sent one. */
    tabTitle: 'Returns',
  },
};
