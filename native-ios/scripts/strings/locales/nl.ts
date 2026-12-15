/**
 * The Dutch copy: every entry of src/i18n/strings.ts and of native/<area>.ts,
 * at the same path, with the same parameters. generate.mjs reads this file,
 * checks it against the English tree (a missing, extra or differently shaped
 * entry stops the script) and writes the `nl` localisation of each catalog key.
 *
 * Wording: informal (je/jij), short and plain, like the English. The words the
 * app keeps to: locatie (a room or area: build 18's space), ruimte (a Thuis space), opbergplek (container), item, wachtrij (drop
 * zone), opbergen (to file), huishouden, thuisserver, QR-label, sticker,
 * labelcode, back-up, herstelcode, Snelfoto (Quick Snap). Typographic quotes
 * and apostrophes (“…”, ’), as in the English.
 *
 * Functions must stay templates the generator can turn into format strings:
 * arguments are placed as they are (only the two type-name functions lower-case
 * theirs, as in English), and a count may change the wording only between 1
 * and every other number.
 */

/** `n(3, 'item', 'items')` → "3 items". */
function n(count: number, one: string, other: string): string {
  return `${count} ${count === 1 ? one : other}`;
}

/** "a", "a en b", "a, b en c". */
function list(parts: readonly string[]): string {
  if (parts.length <= 1) return parts[0] ?? '';
  return `${parts.slice(0, -1).join(', ')} en ${parts[parts.length - 1]}`;
}

const items = (count: number) => n(count, 'item', 'items');
const places = (count: number) => n(count, 'opbergplek', 'opbergplekken');
const rooms = (count: number) => n(count, 'locatie', 'locaties');
const photos = (count: number) => n(count, 'foto', 'foto’s');

/** What src/i18n/format.ts holds for English: relative times and the date locale. */
export const format = {
  /** The locale of `Format.longDate`: "2 september 2026". */
  dateLocale: 'nl_NL',
  ago: {
    justNow: 'zojuist',
    yesterday: 'gisteren',
    minutes: (count: number) => `${n(count, 'minuut', 'minuten')} geleden`,
    hours: (count: number) => `${count} uur geleden`,
    days: (count: number) => `${n(count, 'dag', 'dagen')} geleden`,
    months: (count: number) => `${n(count, 'maand', 'maanden')} geleden`,
    years: (count: number) => `${count} jaar geleden`,
  },
};

export const strings = {
  common: {
    cancel: 'Annuleren',
    delete: 'Verwijderen',
    close: 'Sluiten',
    tryAgain: 'Opnieuw proberen',
    dismiss: 'Sluiten',
    notNow: 'Niet nu',
    showMore: 'Meer tonen',
    undo: 'Ongedaan maken',
    view: 'Bekijken',
    goToHome: 'Naar Start',
    goToSpaces: 'Naar Locaties',
    goBack: 'Terug',
    findAnything: 'Zoek wat je wilt',
    clearSearch: 'Zoekveld wissen',
  },
  tabs: {
    home: 'Start',
    spaces: 'Locaties',
    add: 'Toevoegen',
    addA11y: 'Een item toevoegen',
    addHint: 'Houd ingedrukt voor Snelfoto',
    quickSnapAction: 'Snelfoto',
    scan: 'Scannen',
    dropZone: 'Wachtrij',
    waitingA11y: (count: number) => `${count} in de wachtrij`,
  },
  boot: {
    opening: 'Je voorraad wordt geopend…',
    failedTitle: 'Voorraad kon niet worden geopend',
    failedBody:
      'Je gegevens staan nog op deze telefoon. Probeer het opnieuw. Blijft dit gebeuren, start de app dan opnieuw.',
  },
  a11y: {
    labelCode: (spelled: string) => `label ${spelled}`,
    labelCodeTitle: (spelled: string) => `Labelcode ${spelled}`,
    inPlace: (space: string, container: string, spelled: string) =>
      `In ${space}, ${container}, label ${spelled}`,
    inSpace: (space: string, spelled: string) => `In ${space}, label ${spelled}`,
    inDropZone: 'In de wachtrij, nog niet opgeborgen',
    searchHousehold: 'Zoek in het huishouden',
    searchHint: 'Opent Start met het toetsenbord klaar',
    opensItem: 'Opent het item.',
    opensSpace: 'Opent de locatie',
    opensContainer: 'Opent de opbergplek',
    whereItIs: 'Waar het ligt',
    loading: 'Laden…',
    dismissToast: 'Sluiten',
    availableAction: (label: string) => `${label} beschikbaar`,
  },
  entities: {
    unnamedItem: 'Heeft nog geen naam',
    typeNames: {
      box: 'Doos',
      drawer: 'Lade',
      shelf: 'Plank',
      cabinet: 'Kast',
      bin: 'Bak',
      bag: 'Tas',
      crate: 'Krat',
      other: 'Opbergplek',
    } as Record<string, string>,
    unnamedContainer: (typeName: string) => `Een ${typeName.toLowerCase()} zonder naam`,
    colourNames: {
      '#5B8DEF': 'Blauw',
      '#2E9E4F': 'Groen',
      '#E4572E': 'Oranje',
      '#B15BEF': 'Paars',
      '#E0A800': 'Amber',
      '#0F9BB0': 'Blauwgroen',
    } as Record<string, string>,
    currentColour: 'Huidige kleur',
    iconNames: {
      '🛋️': 'Bank',
      '🍳': 'Pan',
      '🛏️': 'Bed',
      '🚗': 'Auto',
      '🧰': 'Gereedschapskist',
      '📚': 'Boeken',
      '🧺': 'Mand',
      '🏠': 'Huis',
      '🪴': 'Plant',
      '🎒': 'Rugzak',
      '👕': 'Shirt',
      '🚪': 'Deur',
    } as Record<string, string>,
    currentIcon: 'Huidig pictogram',
    items: (count: number) => items(count),
    contents: (count: number) => (count === 0 ? 'Leeg' : items(count)),
    spaceCounts: (containers: number, items: number) =>
      containers === 0
        ? 'Nog geen opbergplekken'
        : items === 0
          ? `${places(containers)}, ${containers === 1 ? 'leeg' : 'allemaal leeg'}`
          : list([places(containers), n(items, 'item', 'items')]),
  },
  rows: {
    itemA11y: (name: string, where: string, quantity: string) => `${name}. ${where}. ${quantity}.`,
    quantity: (count: number) => `Aantal ${count}`,
    noneLeft: 'Niets meer',
    times: (count: number) => `×${count}`,
    added: (ago: string) => `Toegevoegd ${ago}`,
    addedShort: (ago: string) => ago.charAt(0).toUpperCase() + ago.slice(1),
    separator: ' · ',
    spaceA11y: (name: string, counts: string) => `${name}. ${counts}.`,
    containerA11y: (
      label: string,
      type: string,
      spelled: string,
      items: string,
      hasLabel: boolean,
    ) => `${label}, ${type}, label ${spelled}. ${items}${hasLabel ? '. Heeft een QR-label' : ''}.`,
    qrLabel: 'QR-label',
    file: 'Opbergen…',
    fileA11y: (name: string) => `“${name}” opbergen…`,
    deleteA11y: (name: string) => `“${name}” verwijderen`,
    deletePhotoA11y: 'Deze foto verwijderen',
  },
  where: {
    keptIn: 'Bewaard in',
    dropZone: 'Wachtrij',
    notFiledYet: ' · nog niet opgeborgen',
    notFiledNote: 'Nog niet opgeborgen',
  },
  quantity: {
    label: 'Aantal',
    noneRightNow: 'Nu niets meer',
    decrease: (name: string) => `Aantal van ${name} verlagen`,
    increase: (name: string) => `Aantal van ${name} verhogen`,
    decreasePlain: 'Aantal verlagen',
    increasePlain: 'Aantal verhogen',
    field: (name: string) => `Aantal van ${name}`,
    fieldPlain: 'Aantal',
    typeNumber: 'Typ een getal',
    done: 'Klaar',
    chipA11y: (name: string, value: string) => `Aantal van ${name}, ${value}`,
    chipHint: 'Toont de plus- en minknop',
    noneLeftValue: 'niets meer',
    notSaved: 'Het aantal is niet opgeslagen. Probeer het opnieuw.',
    notSavedOffline: 'Het aantal is niet opgeslagen. Controleer de verbinding en probeer het opnieuw.',
    notSavedNamed: (name: string, offline: boolean) =>
      offline
        ? `Het aantal van “${name}” is niet opgeslagen. Controleer de verbinding en probeer het opnieuw.`
        : `Het aantal van “${name}” is niet opgeslagen. Probeer het opnieuw.`,
    gone: 'Dit item is weg, dus het aantal is niet opgeslagen.',
  },
  picker: {
    filter: 'Opbergplek, locatie of code',
    filterA11y: 'Zoek een opbergplek',
    recent: 'Recent',
    dropZone: 'Wachtrij',
    sortLater: 'Later opbergen',
    hereNow: 'Ligt nu hier',
    hereNowA11y: (label: string) => `${label}, ligt nu hier`,
    optionA11y: (label: string, space: string, spelled: string) =>
      `${label}, in ${space}, label ${spelled}`,
    newContainerIn: (space: string) => `Nieuwe opbergplek in ${space}…`,
    newContainerTitle: 'Maak een nieuwe opbergplek',
    noMatch: (query: string) => `Geen opbergplek komt overeen met “${query}”.`,
    none: {
      title: 'Er zijn nog geen opbergplekken',
      body: 'Maak er eerst een in een locatie.',
      action: 'Nieuwe locatie…',
    },
  },
  forms: {
    optional: '(optioneel)',
    discardTitle: 'Wijzigingen weggooien?',
    discardBody: 'Wat je hebt getypt gaat verloren.',
    keepEditing: 'Verder bewerken',
    discard: 'Weggooien',
    required: 'verplicht',
    errorA11y: (error: string) => `fout: ${error}`,
    moreDetails: 'Meer details',
    moreDetailsA11y: (expanded: boolean) => `Meer details, ${expanded ? 'uitgeklapt' : 'ingeklapt'}`,
    categoryLabel: 'Categorie',
    categoryPlaceholder: 'Gereedschap',
    tagsLabel: 'Tags',
    tagsPlaceholder: 'winter, breekbaar',
    tagsHint: 'Scheid tags met komma’s.',
    notesLabel: 'Notities',
    itemNameRequired: 'Geef het item een naam.',
    quantityInvalid: 'Het aantal moet een geheel getal van 0 of meer zijn.',
    codeCounter: (count: number, total: number) => `${count} van ${total} tekens`,
  },
  errors: {
    offline: {
      title: 'De thuisserver antwoordde niet',
      read: 'Controleer de internetverbinding en probeer het opnieuw. Op deze telefoon is niets verloren gegaan.',
      save: 'Het is niet opgeslagen. Controleer de internetverbinding en probeer het opnieuw. Wat je hebt getypt staat er nog.',
    },
    revoked: {
      title: 'Deze telefoon hoort niet meer bij het huishouden',
      body: 'Misschien is hij op een andere telefoon verwijderd. Sluit je opnieuw aan om verder te gaan.',
    },
    gone: {
      item: 'Dit item is weg',
      space: 'Deze locatie zit niet meer in het huishouden',
      container: 'Deze opbergplek zit niet meer in het huishouden',
      body: 'Het is verwijderd, waarschijnlijk op een andere telefoon. Verder is er niets veranderd.',
    },
    conflict: {
      title: 'Dit is op een andere telefoon gewijzigd',
      body: 'Iemand heeft het zojuist op een andere telefoon gewijzigd, dus er is niets overschreven. Probeer het opnieuw om de nieuwste versie te zien.',
    },
    photo: {
      title: 'De foto ontbreekt',
      body: 'Met het item is niets mis. Alleen de foto is niet gevonden op de thuisserver.',
    },
    server: {
      title: 'Er ging iets mis op de thuisserver',
      body: 'Probeer het zo meteen opnieuw. Blijft het gebeuren, dan moet de thuisserver misschien opnieuw worden gestart.',
    },
    local: {
      title: 'Je voorraad kon niet worden gelezen',
      read: 'Probeer het opnieuw. Blijft dit gebeuren, start de app dan opnieuw. Je gegevens staan nog op deze telefoon.',
      save: 'Het is niet opgeslagen. Probeer het opnieuw.',
    },
    refreshFailed: 'Dit kon niet worden vernieuwd. Je ziet wat eerder is geladen.',
    dropZoneLocked: {
      title: 'De wachtrij kan niet worden gewijzigd',
      body: 'Daar wachten nieuwe items tot ze worden opgeborgen.',
      action: 'Naar de wachtrij',
    },
  },
  connection: {
    reconnecting: 'Opnieuw verbinden met de thuisserver… Wat je ziet kan een paar minuten oud zijn.',
    retry: 'Opnieuw proberen',
    shared: 'Gedeeld met het huishouden',
    local: 'Bewaard op deze telefoon',
    sharedReconnecting: 'Gedeeld met het huishouden · opnieuw verbinden',
    connected: 'Verbonden',
    reconnectingShort: 'Opnieuw verbinden…',
  },
  revoked: {
    title: 'Deze telefoon hoort niet meer bij het huishouden',
    body: 'Misschien is hij op een andere telefoon verwijderd. Sluit je opnieuw aan om de voorraad van het huishouden te zien.',
    join: 'Opnieuw aansluiten',
    local: 'Deze telefoon los gebruiken',
  },
  permissions: {
    cameraRationaleTitle: 'Gebruik de camera',
    captureBodyPaired:
      'Foto’s van items worden gedeeld met je huishouden en niet bewaard in je fotobibliotheek.',
    captureBodyLocal: 'Foto’s van items blijven in deze app en komen niet in je fotobibliotheek.',
    scanBody: 'Richt de camera op het label van een doos en de doos gaat meteen open.',
    cameraDeniedTitle: 'Cameratoegang staat uit',
    offBodyCapture: 'Zet die aan in Instellingen, of typ het zelf.',
    offBodyScan: 'Zet die aan in Instellingen, of typ de code zelf.',
    openSettings: 'Open Instellingen',
    grant: 'Camera toestaan',
    choosePhotoInstead: 'Kies een foto',
    typeItInstead: 'Zelf typen',
    typeCodeInstead: 'Typ een code',
    libraryDeniedBody:
      'Fototoegang staat uit. Je kunt die aanzetten in Instellingen, of het item zonder foto toevoegen.',
  },
  suggestions: {
    running: 'Je foto wordt bekeken… je kunt al beginnen te typen.',
    refreshing: 'De details bij je titel worden uitgezocht…',
    applied: 'Voorgesteld op basis van je foto',
    check: 'Controleer de details en pas aan wat niet klopt.',
    refreshed: (name: string) => `Details bijgewerkt voor “${name}”`,
    stale: (name: string) => `Titel gewijzigd in “${name}”`,
    staleBody: 'De categorie en de tags horen nog bij onze eerdere gok.',
    update: 'Werk de andere details bij',
    updateHint: 'Vervangt de categorie en de tags op basis van je titel',
    failed: 'Vul de details zelf in',
    failedBody: {
      not_configured: 'Fotosuggesties zijn op deze telefoon niet ingesteld.',
      offline: 'Er is geen verbinding, dus er zijn geen suggesties.',
      timeout: 'De suggestie duurde te lang.',
      rate_limited: 'Er zijn zojuist te veel foto’s voor suggesties verstuurd. Probeer het zo meteen opnieuw.',
      server_error: 'Suggesties zijn nu niet beschikbaar.',
      malformed_response: 'De suggestie kon niet worden gelezen.',
      unsupported_version: 'Deze versie van de app kan geen suggesties lezen. Werk de app bij.',
      low_confidence: 'De foto was niet duidelijk genoeg voor een gok.',
      unrecognized: 'Het item op de foto werd niet herkend.',
    },
    retry: 'Suggesties opnieuw proberen',
  },
  camera: {
    close: 'Camera sluiten',
    torchState: (on: boolean) => `Zaklamp, ${on ? 'aan' : 'uit'}`,
    notOurs: { title: 'Dit is geen label van ons', body: 'Die code is niet door deze app gemaakt.' },
    scanAgain: 'Opnieuw scannen',
    didNotStartScan: 'De camera is niet gestart. Sluit en probeer het opnieuw, of typ de code zelf.',
  },

  home: {
    title: 'Start',
    settings: 'Instellingen',
    summary: (spaces: number, containers: number, items: number) =>
      `${list([rooms(spaces), places(containers), n(items, 'item', 'items')])}.`,
    searchPlaceholder: 'Zoek wat je wilt',
    unpaired: {
      title: 'Deze telefoon houdt zijn eigen voorraad bij.',
      body: 'Sluit je aan bij je huishouden om één voorraad te delen met iedereen thuis.',
      join: 'Aansluiten bij je huishouden',
      notNowHint: 'Verbergt deze melding op deze telefoon',
    },
    dropZone: {
      title: (count: number) =>
        count === 1 ? '1 item wacht in de wachtrij' : `${count} items wachten in de wachtrij`,
      body: 'Geef ze een plek als je even tijd hebt.',
      bodyOne: 'Geef het een plek als je even tijd hebt.',
      sort: 'Wachtrij opbergen',
      quickSnap: 'Snelfoto',
    },
    recent: 'Onlangs toegevoegd',
    waitingForServer: 'De spullen van je huishouden verschijnen hier zodra de thuisserver antwoordt.',
    recentMoreA11y: 'Meer onlangs toegevoegde items tonen',
    empty: {
      unpaired: {
        title: 'Hier is nog niets opgeslagen',
        body: 'Sluit je aan bij je huishouden om te zien wat er al is, of begin de eigen voorraad van deze telefoon met een locatie.',
        join: 'Aansluiten bij je huishouden',
        start: 'Begin met een locatie',
      },
      paired: {
        titleIn: (household: string) => `In ${household} is nog niets opgeslagen`,
        body: 'Items die op een telefoon in het huishouden worden toegevoegd, verschijnen hier.',
        add: 'Een item toevoegen',
      },
      local: {
        title: 'Hier is nog niets opgeslagen',
        body: 'Voeg het eerste item toe. Het kan in de wachtrij wachten tot je een plek kiest.',
        add: 'Een item toevoegen',
      },
    },
  },
  search: {
    summary: (items: number, places: number) =>
      items + places === 0
        ? 'Niets gevonden'
        : `${list(
            [
              items ? n(items, 'item', 'items') : '',
              places ? n(places, 'plek', 'plekken') : '',
            ].filter(Boolean),
          )} gevonden`,
    items: 'Items',
    places: 'Locaties en opbergplekken',
    keptInThose: 'Bewaard op die plekken',
    total: (name: string, count: number, places: number) =>
      `“${name}”: ×${count} op ${places} plekken`,
    totalNone: (name: string, places: number) => `“${name}”: niets meer op alle ${places} plekken`,
    totalName: (name: string) => `“${name}”:`,
    totalIn: (places: number) => `op ${places} plekken`,
    totalNoneIn: (places: number) => `op alle ${places} plekken`,
    none: {
      title: (query: string) => `Niets met de naam “${query}”`,
      body: 'Probeer minder letters, de naam van een locatie of opbergplek, of de code op het label van een doos, zoals BOX-7K2M.',
      add: (query: string) => `“${query}” toevoegen…`,
    },
    failed: 'Het zoeken is niet afgerond',
    spaceSubtitle: (containers: number, items: number) =>
      `${places(containers)} · ${n(items, 'item', 'items')}`,
    containerSubtitle: (space: string, code: string, items: number) =>
      `${space} · ${code} · ${n(items, 'item', 'items')}`,
    corrected: {
      showing: (typed: string, shown: string) =>
        `Geen resultaten voor “${typed}”. Je ziet de resultaten voor “${shown}”.`,
    },
  },

  spaces: {
    title: 'Locaties',
    count: (spaces: number) => rooms(spaces),
    newSpace: 'Nieuwe locatie',
    start: {
      title: 'Begin met een locatie',
      body: 'Een locatie is een kamer of plek waar je spullen bewaart, zoals een garage, een zolder of een keuken.',
      action: 'Maak je eerste locatie',
      join: 'Toch aansluiten bij je huishouden',
    },
    edit: (name: string) => `${name} bewerken`,
    newContainer: 'Nieuwe opbergplek',
    noContainers: {
      title: (name: string) => `Nog geen opbergplekken in ${name}`,
      body: 'Opbergplekken zijn de dozen, lades en planken in deze locatie. Voeg de eerste toe en leg er dan items in.',
      action: 'Een opbergplek toevoegen',
    },
  },
  spaceForm: {
    newTitle: 'Nieuwe locatie',
    editTitle: 'Locatie bewerken',
    quickAdd: 'Snel toevoegen',
    yourOwn: 'Zelf bedenken',
    alreadyAdded: 'Al toegevoegd',
    presetA11y: (name: string) => `${name}. Maakt de locatie meteen aan.`,
    presetAddedA11y: (name: string) => `${name}. Al toegevoegd.`,
    nameLabel: 'Naam',
    namePlaceholder: 'Bijvoorbeeld Keuken',
    nameRequired: 'Geef de locatie een naam.',
    previewName: 'Keuken',
    previewLabel: 'Zo ziet het eruit op het tabblad Locaties',
    previewNew: 'Nieuwe locatie',
    iconLabel: 'Pictogram',
    colourLabel: 'Kleur',
    create: 'Locatie maken',
    save: 'Wijzigingen opslaan',
    delete: 'Locatie verwijderen…',
    deleteHint: 'Vraagt het eerst, en zegt wat er nog meer wordt verwijderd.',
    deleteTitle: (name: string) => `${name} verwijderen?`,
    deleteBody: (containers: number, items: number, labels: number) =>
      `Hiermee verwijder je ook ${list([places(containers), n(items, 'item', 'items')])}${labels ? `, en ontkoppel je ${n(labels, 'QR-label', 'QR-labels')}` : ''}. Dit kan niet ongedaan worden gemaakt.`,
    deleteEmpty: 'Deze locatie is leeg.',
    deleted: (name: string) => `${name} is verwijderd.`,
    alreadyDeleted: (name: string) => `${name} was al verwijderd, waarschijnlijk op een andere telefoon.`,
    deleteFailed: (name: string, offline: boolean) =>
      offline
        ? `${name} is niet verwijderd. Controleer de verbinding en probeer het opnieuw.`
        : `${name} is niet verwijderd. Probeer het opnieuw.`,
    saved: 'Wijzigingen opgeslagen.',
    created: (name: string) => `${name} is toegevoegd.`,
    notCreated: (name: string, offline: boolean) =>
      offline
        ? `${name} is niet toegevoegd. Controleer de verbinding en probeer het opnieuw.`
        : `${name} is niet toegevoegd. Probeer het opnieuw.`,
    notSaved: (name: string, offline: boolean) =>
      offline
        ? `De wijzigingen aan ${name} zijn niet opgeslagen. Controleer de verbinding en probeer het opnieuw.`
        : `De wijzigingen aan ${name} zijn niet opgeslagen. Probeer het opnieuw.`,
    presetNames: {
      garage: 'Garage',
      wardrobe: 'Kledingkast',
      loft: 'Zolder',
      cellar: 'Kelder',
    } as Record<string, string>,
  },
  containerForm: {
    newTitle: 'Nieuwe opbergplek',
    editTitle: 'Opbergplek bewerken',
    inSpace: (space: string) => `In ${space}`,
    typeLabel: 'Soort',
    nameLabel: 'Naam',
    namePlaceholder: 'Winterkleren',
    nameHint: 'Laat het leeg en de opbergplek heet zoals zijn labelcode.',
    spaceLabel: 'Locatie',
    codeStays: (code: string) =>
      `De labelcode blijft ${code}, omdat die op het label is gedrukt.`,
    codeNote: 'Staat op het label, dus verandert nooit.',
    create: 'Opbergplek maken',
    save: 'Wijzigingen opslaan',
    delete: 'Opbergplek verwijderen…',
    deleteHint: 'Vraagt het eerst, en zegt wat er nog meer wordt verwijderd.',
    deleteTitle: (label: string) => `${label} verwijderen?`,
    deleteBody: (items: number, hasLabel: boolean) =>
      `Hiermee verwijder je ook ${n(items, 'item', 'items')}${hasLabel ? ' en ontkoppel je het QR-label' : ''}. Dit kan niet ongedaan worden gemaakt.`,
    deleteEmpty: (hasLabel: boolean) =>
      `Deze opbergplek is leeg.${hasLabel ? ' Het QR-label wordt ontkoppeld.' : ''}`,
    deleted: (label: string) => `${label} is verwijderd.`,
    alreadyDeleted: (label: string) => `${label} was al verwijderd, waarschijnlijk op een andere telefoon.`,
    deleteFailed: (label: string, offline: boolean) =>
      offline
        ? `${label} is niet verwijderd. Controleer de verbinding en probeer het opnieuw.`
        : `${label} is niet verwijderd. Probeer het opnieuw.`,
    saved: 'Wijzigingen opgeslagen.',
    created: (label: string) => `${label} is toegevoegd.`,
    notCreated: (offline: boolean) =>
      offline
        ? 'De opbergplek is niet toegevoegd. Controleer de verbinding en probeer het opnieuw.'
        : 'De opbergplek is niet toegevoegd. Probeer het opnieuw.',
    notSaved: (label: string, offline: boolean) =>
      offline
        ? `De wijzigingen aan ${label} zijn niet opgeslagen. Controleer de verbinding en probeer het opnieuw.`
        : `De wijzigingen aan ${label} zijn niet opgeslagen. Probeer het opnieuw.`,
  },

  container: {
    edit: (label: string) => `${label} bewerken`,
    crumbA11y: (space: string) => `In ${space}. Opent de locatie.`,
    sub: (type: string, items: number) => `${type} · ${n(items, 'item', 'items')}`,
    qrLinked: 'QR-label',
    qrLinkedA11y: 'QR-label, gekoppeld. Opent het label.',
    qrNone: 'Een QR-label toevoegen',
    inHere: 'Hierin',
    addHere: 'Hier toevoegen',
    takePhotoA11y: 'Maak een foto van een nieuw item',
    takePhoto: 'Maak een foto',
    empty: {
      title: (type: string) => `Deze ${type.toLowerCase()} is leeg`,
      body: 'Voeg het eerste item toe met een foto, of typ de naam.',
    },
  },
  qr: {
    title: 'QR-label',
    cardA11y: (label: string, spelled: string) => `QR-label voor ${label}, label ${spelled}`,
    hint: 'Print dit en plak het op de opbergplek. Scan je het met deze app of met de camera van de telefoon, dan gaat de opbergplek meteen open.',
    share: 'Label delen…',
    shareMessage: (label: string, code: string) => `${label} (${code})`,
    shareFailed: 'Het label kon niet worden gedeeld. Probeer het opnieuw.',
    problems: 'Als de sticker kwijt of beschadigd is',
    replace: 'Label vervangen…',
    replaceTitle: 'Dit label vervangen?',
    replaceBody:
      'De huidige sticker opent deze opbergplek dan niet meer. Doe dit alleen als het label kwijt of beschadigd is.',
    replaceConfirm: 'Vervangen',
    remove: 'Label verwijderen…',
    removeTitle: 'Dit label verwijderen?',
    removeBody:
      'De opbergplek en alles wat erin zit blijven precies zoals ze zijn. Alleen opent de sticker haar niet meer.',
    removeConfirm: 'Verwijderen',
    made: 'Nieuw label gemaakt. Print het en vervang de oude sticker.',
    removed: 'Label verwijderd.',
    none: {
      title: (label: string) => `Nog geen QR-label op ${label}`,
      body: 'Maak een label om te printen, of koppel een sticker die je al hebt geprint.',
    },
    make: 'Een QR-label maken',
    link: 'Een geprinte sticker koppelen',
    makeFailed: (offline: boolean) =>
      offline
        ? 'Het label is niet gemaakt. Controleer de verbinding en probeer het opnieuw.'
        : 'Het label is niet gemaakt. Probeer het opnieuw.',
    replaceFailed: (offline: boolean) =>
      offline
        ? 'Het label is niet vervangen, dus de oude sticker werkt nog. Controleer de verbinding en probeer het opnieuw.'
        : 'Het label is niet vervangen, dus de oude sticker werkt nog. Probeer het opnieuw.',
    removeFailed: (offline: boolean) =>
      offline
        ? 'Het label is niet verwijderd, dus de sticker opent deze opbergplek nog. Controleer de verbinding en probeer het opnieuw.'
        : 'Het label is niet verwijderd, dus de sticker opent deze opbergplek nog. Probeer het opnieuw.',
    containerGone: 'Deze opbergplek zit niet meer in het huishouden. Verder is er niets veranderd.',
    alreadyLabelled: 'Deze opbergplek heeft al een label, dus er is geen nieuw gemaakt.',
  },
  link: {
    title: (label: string) => `Scan de sticker voor ${label}`,
    titlePlain: 'Scan de sticker',
    replaceTitle: (label: string) => `Het label op ${label} vervangen?`,
    replaceBody: (label: string) =>
      `${label} heeft al een label. De oude sticker opent de opbergplek dan niet meer.`,
    replace: 'Vervangen',
    moveTitle: (label: string) => `Deze sticker verplaatsen naar ${label}?`,
    moveBody: (from: string, to: string) =>
      `Nu opent hij ${from}. Hierna opent hij ${to}.`,
    move: 'Sticker verplaatsen',
    linked: (label: string) => `Sticker gekoppeld aan ${label}.`,
    already: (label: string) => `Deze sticker opent ${label} al.`,
    checking: 'De sticker wordt gelezen…',
    linking: 'De sticker wordt gekoppeld…',
    notLinked: (label: string) => `De sticker is niet gekoppeld aan ${label}. Probeer het opnieuw.`,
  },

  item: {
    photoA11y: (name: string) => `Foto van ${name}. Opent schermvullend.`,
    photoA11yUnnamed: 'Foto van dit item. Opent schermvullend.',
    nameIt: {
      label: 'Wat is het?',
      a11y: 'Naam',
      placeholder: 'Geef het een naam',
      save: 'Naam opslaan',
      failed: 'De naam is niet opgeslagen. Probeer het opnieuw.',
      failedOffline: 'De naam is niet opgeslagen. Controleer de verbinding en probeer het opnieuw.',
      justNamed: (name: string) => `Het heeft zojuist de naam “${name}” gekregen.`,
      namedMeanwhile: (name: string) =>
        `Het heeft zojuist de naam “${name}” gekregen. Sla de naam opnieuw op om de jouwe te houden.`,
      useName: (name: string) => `Gebruik “${name}”`,
    },
    move: 'Verplaatsen…',
    moveA11y: (name: string) => `“${name}” verplaatsen…`,
    moveA11yUnnamed: 'Dit item verplaatsen…',
    fileIt: 'Opbergen…',
    fileItA11y: (name: string) => `“${name}” opbergen…`,
    fileItA11yUnnamed: 'Dit item opbergen…',
    editDetails: 'Details bewerken',
    editDetailsA11y: (name: string) => `Details van “${name}” bewerken`,
    stampAdded: (date: string) => `Toegevoegd op ${date}.`,
    stampChanged: (ago: string) => `Laatst gewijzigd ${ago}.`,
    delete: 'Item verwijderen…',
    deleteA11y: (name: string) => `“${name}” verwijderen…`,
    deleteTitle: (name: string) => `“${name}” verwijderen?`,
    deleteTitleUnnamed: 'Dit item verwijderen?',
    deleteBodyPaired:
      'Hiermee verdwijnen het item en de foto uit het huishouden, op elke telefoon. Dit kan niet ongedaan worden gemaakt.',
    deleteBodyLocal: 'Hiermee verdwijnen het item en de foto van deze telefoon. Dit kan niet ongedaan worden gemaakt.',
    deleted: (name: string) => `“${name}” is verwijderd.`,
    deletedUnnamed: 'Het item is verwijderd.',
    alreadyDeleted: (name: string) => `“${name}” was al verwijderd, waarschijnlijk op een andere telefoon.`,
    alreadyDeletedUnnamed: 'Het item was al verwijderd, waarschijnlijk op een andere telefoon.',
    deleteFailed: (offline: boolean) =>
      offline
        ? 'Het item is niet verwijderd. Controleer de verbinding en probeer het opnieuw.'
        : 'Het item is niet verwijderd. Probeer het opnieuw.',
    progress: (waiting: number) => (waiting === 1 ? 'De laatste in de wachtrij' : `Nog ${waiting} in de wachtrij`),
    photoChange: {
      replace: 'Foto vervangen',
      add: 'Foto toevoegen',
      replaced: 'Foto vervangen.',
      added: 'Foto toegevoegd.',
      failedOffline: 'De foto is niet opgeslagen. Controleer de verbinding en probeer het opnieuw.',
      failed: 'De foto is niet opgeslagen. Probeer het opnieuw.',
    },
  },
  editItem: {
    title: 'Details bewerken',
    nameLabel: 'Naam',
    save: 'Wijzigingen opslaan',
    saved: 'Wijzigingen opgeslagen.',
    conflict:
      'Iemand heeft dit item op een ander apparaat gewijzigd terwijl je aan het bewerken was. Die wijzigingen zijn hieronder ingevuld. Sla opnieuw op om ook de jouwe te houden, of annuleer om alleen die van de ander te houden.',
    notSaved: 'De wijzigingen zijn niet opgeslagen. Ze staan er nog, dus probeer het opnieuw.',
  },
  move: {
    titleMove: (name: string) => `“${name}” verplaatsen`,
    titleFile: (name: string) => `“${name}” opbergen`,
    titleMoveUnnamed: 'Dit item verplaatsen',
    titleFileUnnamed: 'Dit item opbergen',
    movedTo: (container: string, space: string) => `Verplaatst naar ${container} (${space}).`,
    filedIn: (container: string, space: string) => `Opgeborgen in ${container} (${space}).`,
    filedLast: (container: string, space: string) =>
      `Opgeborgen in ${container} (${space}). Alles is opgeborgen.`,
    undoA11y: (name: string) => `Verplaatsen van ${name} ongedaan maken`,
    undoA11yUnnamed: 'Verplaatsen van dit item ongedaan maken',
    undone: 'Verplaatsing ongedaan gemaakt.',
    alreadyMoved: (container: string) =>
      `Iemand heeft het op een ander apparaat al naar ${container} verplaatst.`,
    alreadyMovedToDropZone: 'Iemand heeft het op een ander apparaat al naar de wachtrij verplaatst.',
    failed: 'Het is niet verplaatst. Controleer de verbinding en probeer het opnieuw.',
    failedOther: 'Het is niet verplaatst. Probeer het opnieuw.',
    gone: 'Dit item is weg. Het is verwijderd, waarschijnlijk op een andere telefoon.',
    undoGone: 'Het kon niet ongedaan worden gemaakt, omdat het item is verwijderd.',
    undoConflict: 'Het kon niet ongedaan worden gemaakt, omdat het item daarna opnieuw is gewijzigd.',
    undoFailed: 'Het kon niet ongedaan worden gemaakt. Controleer de verbinding en probeer het opnieuw.',
    undoFailedOther: 'Het kon niet ongedaan worden gemaakt. Probeer het opnieuw.',
  },
  photo: {
    close: 'Foto sluiten',
    a11y: (name: string) => `Foto van ${name}`,
    a11yUnnamed: 'Foto van dit item',
  },

  add: {
    title: 'Een item toevoegen',
    titleTo: (container: string) => `Toevoegen aan ${container}`,
    placeTitle: 'Waar komt het te liggen?',
    back: 'Terug',
    nameLabel: 'Wat is het?',
    nameA11y: 'Naam, verplicht',
    namePlaceholder: 'Bijvoorbeeld AA-batterijen',
    nameRequired: 'Geef het item een naam.',
    addPhoto: 'Een foto toevoegen',
    photoOptions: 'Foto-opties',
    retake: 'Opnieuw maken',
    removePhoto: 'Foto verwijderen',
    where: 'Waar het komt te liggen',
    dropZone: 'Wachtrij',
    sortLater: 'Later opbergen',
    elsewhere: 'Ergens anders…',
    elsewhereHint: 'Toont elke locatie en opbergplek',
    placesFailed: 'Je opbergplekken konden niet worden geladen. De wachtrij werkt nog wel.',
    howMany: 'Hoeveel',
    snapSeveral: 'Meerdere tegelijk fotograferen…',
    save: 'Opslaan',
    saveA11yDropZone: 'Opslaan in de wachtrij',
    saveA11y: (container: string, space: string) => `Opslaan in ${container}, ${space}`,
    saveAndAnother: 'Opslaan en nog een toevoegen',
    savedIn: (container: string, space: string) => `Opgeslagen in ${container} (${space}).`,
    savedInDropZone: 'Opgeslagen in de wachtrij.',
    saved: 'Opgeslagen.',
    savedNext: 'Opgeslagen. Voeg het volgende toe.',
    undoA11y: (name: string) => `Toevoegen van ${name} ongedaan maken`,
    removedAgain: 'Weer verwijderd.',
    undoFailed: (offline: boolean) =>
      offline
        ? 'Het is niet verwijderd. Controleer de verbinding en probeer het opnieuw.'
        : 'Het is niet verwijderd. Probeer het opnieuw.',
    draft: 'Dit zijn je niet-opgeslagen details van eerder.',
    clearDraft: 'Wissen',
    discardTitle: 'Dit item weggooien?',
    discardBody: 'Wat je hebt getypt gaat verloren.',
  },

  dropZone: {
    title: 'Wachtrij',
    quickSnap: 'Snelfoto',
    intro2: (count: number) =>
      `${n(count, 'item wacht', 'items wachten')} op een plek. Open er een om het een naam te geven en berg het dan op.`,
    emptyAll: {
      title: 'Alles is opgeborgen',
      body: 'Items die zonder plek zijn toegevoegd en Snelfoto’s wachten hier tot ze een plek krijgen.',
      action: 'Snelfoto',
    },
  },
  capture: {
    modeLabel: 'Opnamemodus',
    modeSingle: 'Eén item',
    modeFast: 'Meerdere',
    singleHint: 'Tik om scherp te stellen en vul dan het kader.',
    tapToFocus: 'Camera scherpstellen',
    fastHint: 'Blijf foto’s maken. Van elke foto wordt een item gemaakt.',
    saving: 'Je foto wordt opgeslagen…',
    done: 'Klaar',
    identified: (count: number) => `${count} herkend`,
    identifying: (count: number) => `${count} herkennen…`,
    identifiedPartly: (identified: number, unnamed: number) =>
      `${identified} herkend · ${unnamed} zonder naam`,
    savedUnnamed: (count: number) => `${count} opgeslagen · geef ${count === 1 ? 'het' : 'ze'} later een naam`,
    failedSome: (count: number) =>
      count === 1
        ? '1 foto kon niet worden opgeslagen. Verder is er niets verloren gegaan.'
        : `${count} foto’s konden niet worden opgeslagen. Verder is er niets verloren gegaan.`,
    into: 'Naar de wachtrij',
    intoContainerA11y: (container: string, space: string, spelled: string) =>
      `Foto’s gaan naar ${container}, in ${space}, label ${spelled}`,
    intoSpaceA11y: (space: string, spelled: string) =>
      `Foto’s gaan naar de opbergplek in ${space}, label ${spelled}`,
    intoDropZoneA11y: 'Foto’s gaan naar de wachtrij',
    close: 'Camera sluiten',
    flash: (on: boolean) => `Flits, ${on ? 'aan' : 'uit'}`,
    finishSetFirst: 'Rond eerst deze reeks af',
    library: 'Kies een foto',
    manual: 'Zelf typen',
    takePhoto: 'Foto maken',
    doneA11y: (count: number) =>
      count === 0 ? 'Klaar' : `Klaar, ${n(count, 'foto', 'foto’s')} gemaakt`,
    didNotStart: 'De camera is niet gestart. Sluit en probeer het opnieuw, of typ het zelf.',
    libraryFailed: 'Die foto kon niet worden geopend.',
    noPhoto: 'De camera heeft de foto niet gemaakt. Probeer het opnieuw, of typ het zelf.',
    notProcessed: 'Die foto kon niet worden opgeslagen. Probeer het opnieuw, of typ het zelf.',
    noRoom:
      'Er is niet genoeg vrije ruimte op deze telefoon voor een foto. Maak ruimte vrij, of typ het zelf.',
  },
  review: {
    title: 'Nakijken',
    savedTo: (count: number, container: string) => `${count} opgeslagen in ${container}`,
    savedToDropZone: (count: number) => `${count} opgeslagen in de wachtrij`,
    savingTitle: (count: number) => `${n(count, 'foto', 'foto’s')} opslaan…`,
    savingFirst: 'Ze verschijnen hier zodra ze zijn opgeslagen.',
    pending: (count: number) => `Nog ${count} opslaan…`,
    toName: (count: number) =>
      count === 1 ? '1 heeft nog een naam nodig' : `${count} hebben nog een naam nodig`,
    allNamed: 'Alles heeft een naam',
    maybeLost: 'Sommige foto’s zijn misschien niet opgeslagen.',
    done: 'Klaar',
    keepShooting: 'Verder fotograferen',
    doneDropZone: (count: number) =>
      count === 1 ? '1 item staat in de wachtrij.' : `${count} items staan in de wachtrij.`,
    doneContainer: (count: number, container: string) =>
      `${n(count, 'item', 'items')} toegevoegd aan ${container}.`,
    viewDropZoneA11y: 'De wachtrij bekijken',
    deleteTitle: 'Dit item verwijderen?',
    deleteBodyPaired:
      'Hiermee verdwijnen het item en de foto uit het huishouden, op elke telefoon. Dit kan niet ongedaan worden gemaakt.',
    deleteBodyLocal: 'Hiermee verdwijnen het item en de foto van deze telefoon. Dit kan niet ongedaan worden gemaakt.',
    deleteFailed: (offline: boolean) =>
      offline
        ? 'Het item is niet verwijderd. Controleer de verbinding en probeer het opnieuw.'
        : 'Het item is niet verwijderd. Probeer het opnieuw.',
    nothing: {
      title: 'Er is niets opgeslagen',
      body: 'Geen van de foto’s uit deze reeks kon worden opgeslagen. Ga terug en probeer het opnieuw.',
      action: 'Opnieuw proberen',
    },
    emptied: {
      title: 'Er zit niets meer in deze reeks',
      body: 'De items zijn verwijderd of ergens anders opgeborgen. Fotografeer verder, of tik op Klaar.',
    },
  },

  scan: {
    title: 'Scan een label',
    hint: 'Richt de camera op het label van een doos.',
    invalidTitle: 'Dit is geen label van ons',
    invalidBody: 'Die code is niet door deze app gemaakt.',
    scanAgain: 'Opnieuw scannen',
    typeCode: 'Typ een code',
    codeTitle: 'Typ een labelcode',
    codePlaceholder: 'Bijvoorbeeld BOX-7K2M',
    backToCamera: 'Terug naar de camera',
    opening: 'Dat label wordt geopend…',
  },
  deepLink: {
    title: 'QR-label',
    opening: 'Dat label wordt geopend…',
    newTitle: 'Nieuw label',
    newBody: 'Dit label is nog niet aan een opbergplek gekoppeld. Kies de opbergplek waar het op zit.',
    replaceTitle: (label: string) => `Het label op ${label} vervangen?`,
    replaceBody: (label: string) =>
      `${label} heeft al een label. De oude sticker opent de opbergplek dan niet meer.`,
    replace: 'Vervangen',
    linked: (label: string) => `Label gekoppeld aan ${label}.`,
    linkFailed: (offline: boolean) =>
      offline
        ? 'Het label is niet gekoppeld. Controleer de verbinding en probeer het opnieuw.'
        : 'Het label is niet gekoppeld. Probeer het opnieuw.',
    containerGone: 'Die opbergplek zit niet meer in het huishouden. Kies een andere.',
  },

  settings: {
    title: 'Instellingen',
    household: 'Huishouden',
    joinedAs: (name: string) => `Aangesloten als “${name}”`,
    thisPhoneOnly: 'Alleen deze telefoon',
    onThisPhone: 'Op deze telefoon',
    backup: 'Back-up buiten dit toestel',
    help: 'Hulp',
    howItWorks: 'Hoe het werkt',
    privacy: 'Privacy en je gegevens',
    about: 'Over',
    version: 'Versie',
    technical: 'Technische details',
    environment: 'Omgeving',
    schema: 'Databaseschema',
    schemaValue: (version: number) => `v${version}`,
    suggestions: 'Fotosuggesties',
    suggestionsOn: 'Aan',
    suggestionsOff: 'Niet ingesteld',
    serverAddress: 'Adres van de thuisserver',
    backupSummary: {
      off: 'Uit',
      on: 'Aan',
      notYetRun: 'Aan, nog niet uitgevoerd',
      working: 'Back-up maken…',
      attention: 'Vraagt aandacht',
      notConfigured: 'Niet ingesteld',
    },
  },
  household: {
    screenTitle: 'Huishouden',
    joinHeading: 'Aansluiten bij je huishouden',
    joinBody: 'Daarna ziet en wijzigt deze telefoon dezelfde voorraad als iedereen thuis.',
    thisPhoneIs: (name: string) => `Deze telefoon is “${name}”`,
    partOf: (household: string) => `Hoort bij ${household}.`,
    phones: 'Telefoons in dit huishouden',
    thisPhone: 'Deze telefoon',
    lastUsed: (ago: string) => `Laatst gebruikt ${ago}`,
    neverUsed: 'Nooit gebruikt',
    phoneA11y: (name: string, meta: string) => `${name}, ${meta}`,
    remove: 'Verwijderen…',
    removeA11y: (name: string) => `${name} verwijderen`,
    removeTitle: (name: string) => `“${name}” verwijderen?`,
    removeBody:
      'De telefoon ziet en wijzigt het huishouden meteen niet meer. Er wordt niets uit de voorraad verwijderd. Met de huishoudcode kan hij zich opnieuw aansluiten.',
    removeConfirm: 'Verwijderen',
    removed: (name: string) => `${name} is verwijderd.`,
    removeOffline: (name: string) =>
      `“${name}” is niet verwijderd. Controleer de internetverbinding en probeer het opnieuw.`,
    phonesOffline: 'De telefoons verschijnen hier zodra de thuisserver antwoordt.',
    importNotice: (spaces: number, items: number) =>
      `Voordat deze telefoon zich aansloot, had hij een eigen voorraad: ${list([rooms(spaces), n(items, 'item', 'items')])}.`,
    importAction: 'Kopieer die naar het huishouden…',
    notNeeded: 'Niet nodig',
    importConfirmTitle: 'De voorraad van deze telefoon naar het huishouden kopiëren?',
    importConfirmBody:
      'De locaties, opbergplekken, items en foto’s worden aan de voorraad van het huishouden toegevoegd. Doe dit voordat je op deze telefoon iets toevoegt of wijzigt, zodat er niets nieuwers wordt overschreven.',
    importConfirm: 'Kopiëren',
    copied: (items: number, photos: number) =>
      `${n(items, 'item', 'items')} en ${n(photos, 'foto', 'foto’s')} naar het huishouden gekopieerd.`,
    leave: 'Huishouden verlaten…',
    leaveTitle: 'Het huishouden verlaten?',
    leaveBody:
      'Deze telefoon toont de voorraad van het huishouden dan niet meer. Wat hij zag terwijl hij aangesloten was, blijft op deze telefoon staan als een kopie die onvolledig kan zijn. Het huishouden en de andere telefoons veranderen niet.',
    leaveConfirm: 'Verlaten',
    left: 'Deze telefoon heeft het huishouden verlaten.',
    joined: (household: string) => `Deze telefoon hoort nu bij ${household}.`,
    server: (host: string) => `Thuisserver: ${host}`,
  },
  join: {
    codeLabel: 'Huishoudcode',
    codeHint:
      'Vraag ernaar bij wie de thuisserver heeft ingesteld. De code is één keer getoond, toen het huishouden werd aangemaakt. Kleine letters en ontbrekende streepjes zijn geen probleem.',
    nameLabel: 'Naam voor deze telefoon',
    namePlaceholder: 'Geef deze telefoon een naam',
    nameHint: 'De andere telefoons zien deze naam. Je kunt hem later alleen wijzigen door je opnieuw aan te sluiten.',
    submit: 'Aansluiten bij huishouden',
    busy: 'Aansluiten…',
    badChars: (chars: string) =>
      `In die code staat een teken dat er nooit in voorkomt (${chars}). Controleer de code bij wie de thuisserver heeft ingesteld.`,
    codeRequired: 'Typ de huishoudcode. Wie de thuisserver heeft ingesteld, heeft die.',
    wrongLength: (count: number) => `De code heeft 26 letters en cijfers. Deze heeft er ${count}.`,
    nameRequired: 'Geef deze telefoon een naam.',
    refused: 'Die code is niet geaccepteerd. Controleer de code bij wie de thuisserver heeft ingesteld.',
    offline:
      'De thuisserver antwoordde niet. Controleer of deze telefoon online is en probeer het opnieuw. Aansluiten heeft internet nodig, ook thuis.',
    other: 'Aansluiten is niet gelukt. Probeer het zo meteen opnieuw.',
  },
  backup: {
    title: 'Back-up',
    unavailable:
      'Back-up is in deze versie niet ingesteld. Alles blijft op deze telefoon, en als je de app verwijdert, is het weg.',
    pairedNote:
      'Deze telefoon hoort bij een huishouden. De thuisserver bewaart de voorraad van het huishouden; deze back-up dekt alleen de kopie op deze telefoon.',
    keepTitle: 'Bewaar een kopie buiten deze telefoon',
    keepBody:
      'Als deze telefoon kwijtraakt of wordt gewist, of als de app wordt verwijderd, verdwijnt de voorraad mee. Back-up bewaart een kopie van de database en de foto’s ergens anders, zodat je ze kunt terughalen.',
    keepCode:
      'Er is geen account en geen e-mailadres: een herstelcode is de enige weg terug naar de back-up, en niemand kan die voor je terugvinden.',
    turnOn: 'Back-up aanzetten',
    turnOnHint: 'Maakt een herstelcode en uploadt een eerste back-up',
    restoreTitle: 'Herstellen met een herstelcode',
    restoreBody:
      'Voer de code in om een opgeslagen voorraad op deze telefoon te zetten. Dat vervangt wat nu op deze telefoon staat.',
    codeLabel: 'Herstelcode',
    codeHint: 'Kleine letters en ontbrekende streepjes zijn geen probleem.',
    badChars: (chars: string) =>
      `In die code staat een teken dat er nooit in voorkomt (${chars}). Vergelijk de code met wat je hebt opgeschreven.`,
    restore: 'Herstellen…',
    restoreConfirmTitle: 'Vervangen wat op deze telefoon staat?',
    restoreConfirmBody:
      'Alles op deze telefoon wordt vervangen door de back-up. Dit kan niet ongedaan worden gemaakt.',
    restoreConfirm: 'Vervangen',
    restored: 'Je voorraad is terug. De foto’s zijn zo meteen klaar met downloaden.',
    writeDownTitle: 'Schrijf dit nu op',
    writeDownBody:
      'Dit is de enige weg terug naar je back-up. De code wordt nergens anders bewaard en kan niet opnieuw worden uitgegeven.',
    share: 'Herstelcode delen…',
    saved: 'Ik heb de code bewaard',
    onTitle: 'Back-up staat aan',
    lastBackup: (ago: string) => `Laatste back-up ${ago}`,
    noBackupYet: 'Er is nog geen back-up afgerond.',
    working: 'Back-up maken…',
    automatic: 'Back-ups worden automatisch gemaakt als je de app opent, hooguit één keer per 15 minuten.',
    backUpNow: 'Nu een back-up maken',
    errorTitle: 'De laatste back-up is niet afgerond',
    codeTitle: 'Je herstelcode',
    codeBody:
      'Nodig om op een nieuwe telefoon te herstellen. Behandel de code als een wachtwoord: wie hem heeft, kan deze voorraad lezen.',
    showCode: 'Herstelcode tonen',
    reasons: {
      malformed:
        'Die code is niet volledig. Hij heeft 26 tekens, meestal geschreven in groepjes van vijf.',
      offline:
        'Geen verbinding. Je voorraad staat veilig op deze telefoon. Probeer het opnieuw als je weer online bent.',
      timeout: 'De verbinding viel weg voordat de back-up klaar was. Probeer het opnieuw.',
      unauthorized: 'Die code is niet geaccepteerd.',
      notFound: 'Onder die code is nog geen back-up opgeslagen.',
      quotaExceeded: 'Dit account heeft zijn opslaglimiet bereikt.',
      tooLarge: 'Deze voorraad is te groot voor één back-up.',
      corrupted: 'Die back-up kon niet worden gelezen. Op deze telefoon is niets gewijzigd.',
      notConfigured: 'Back-up is in deze versie niet beschikbaar.',
      other: 'De back-updienst was niet bereikbaar. Je voorraad staat veilig op deze telefoon.',
    },
  },
  privacy: {
    title: 'Privacy en je gegevens',
    householdTitle: 'Als deze telefoon bij een huishouden hoort',
    householdBody:
      'De voorraad staat op de thuisserver van je huishouden, en deze telefoon bewaart een kopie van wat hij leest en schrijft. Foto’s staan in de privéopslag van het huishouden, zodat elke telefoon in het huishouden ze kan zien. Voor wijzigingen is een internetverbinding nodig, ook thuis. Andere telefoons in het huishouden zien alles wat je toevoegt.',
    whereTitle: 'Waar je voorraad staat',
    whereBody:
      'Locaties, opbergplekken, items, notities en foto’s staan in een database op deze telefoon. Uit die kopie leest de app, en alles blijft werken zonder enig netwerk.',
    whereBodyPaired:
      'Locaties, opbergplekken, items, notities en foto’s die deze telefoon heeft gelezen of geschreven, staan in een database op deze telefoon.',
    backupOff:
      'Back-up staat uit tot je hem aanzet. Doe je dat, dan wordt een kopie van die database en je foto’s geüpload, zodat je ze kunt terughalen als je deze telefoon kwijtraakt of vervangt. Laat je hem uit, dan wordt er niets geüpload en verdwijnt alles als je de app verwijdert.',
    backupOffPaired:
      'Back-up staat uit tot je hem aanzet. Doe je dat, dan wordt een kopie van de database en de foto’s van deze telefoon geüpload, zodat je ze kunt terughalen als je deze telefoon kwijtraakt of vervangt. Laat je hem uit, dan verdwijnt de kopie van deze telefoon als je de app verwijdert; de voorraad van het huishouden blijft op de thuisserver staan.',
    noBackupService:
      'Back-up is in deze versie niet ingesteld, dus er wordt nergens iets geüpload. Als je de app verwijdert, is alles weg.',
    noBackupServicePaired:
      'Back-up is in deze versie niet ingesteld, dus de kopie van deze telefoon wordt nergens anders geüpload. Als je de app verwijdert, is die kopie weg.',
    backupTitle: 'Als je back-up aanzet',
    backupAccount:
      'Er is geen account, geen e-mailadres en geen wachtwoord. De app maakt op deze telefoon een herstelcode en bewaart je back-up onder een naam die daarvan is afgeleid. Die code is de enige manier om bij de back-up te komen, ook voor ons. Hij is niet terug te halen, en als je hem kwijtraakt kan niemand de back-up openen, ook jij niet.',
    backupPassword:
      'Wie de code heeft, kan die voorraad lezen, dus behandel hem als een wachtwoord. Uploads gaan over een versleutelde verbinding. Je vijf nieuwste momentopnamen van de database worden bewaard, zodat een fout die je later opmerkt nog kan worden hersteld.',
    backupLocal:
      'Back-up aanzetten verandert niets aan wat op deze telefoon staat. Verwijder je een item, dan wordt ook de opgeslagen kopie van de foto verwijderd.',
    cameraTitle: 'Camera en foto’s',
    cameraUse:
      'De camera wordt voor twee dingen gebruikt: een item fotograferen dat je toevoegt, en een QR-label scannen.',
    photosLocal:
      'Foto’s die je in de app maakt, komen in de eigen privéopslag van de app, niet in je filmrol.',
    photosPaired:
      'Foto’s die je in de app maakt, komen in de eigen privéopslag van de app en, zolang deze telefoon bij een huishouden hoort, in de privéopslag van het huishouden. Ze komen niet in je filmrol.',
    photosResized: (maxDimension: number) =>
      `Een foto importeren maakt er een kopie van; het origineel blijft onaangeroerd. Elke foto wordt verkleind tot hooguit ${maxDimension} pixels aan de lange zijde en opnieuw opgeslagen als WebP-afbeelding, samen met een kleine miniatuur voor in lijsten.`,
    photosDeleted:
      'Verwijder je een item, de opbergplek of de locatie, dan wordt ook het fotobestand van deze telefoon verwijderd.',
    suggestionsTitle: 'Fotosuggesties',
    suggestionsSent:
      'Als je een item met een foto toevoegt, wordt die ene afbeelding naar onze dienst gestuurd om een naam, categorie en tags voor te stellen. De suggestie is niet meer dan een suggestie: je kunt haar aanpassen of negeren, en een item opslaan kan altijd zonder.',
    suggestionsPrivate:
      'Afbeeldingen worden alleen voor dat ene verzoek verstuurd en worden niet gebruikt om een profiel van je op te bouwen. Je notities en de andere details van items worden nooit verstuurd.',
    suggestionsOff:
      'Fotosuggesties zijn in deze versie niet ingesteld, dus er wordt nooit een afbeelding voor suggesties verstuurd. Items voeg je altijd toe door de details te typen.',
    diagnosticsTitle: 'Diagnose',
    diagnosticsBody:
      'Diagnosegebeurtenissen leggen alleen tijden en soorten uitkomsten vast: hoe lang iets duurde en of het lukte. Namen van items, notities, foto’s, zoektekst en QR-codes worden eruit gefilterd voordat er iets wordt vastgelegd, en in deze versie staat geen crash- of analysedienst aan.',
    offlineTitle: 'Offline werken',
    offlineBody:
      'Alles behalve fotosuggesties en back-up werkt zonder enige netwerkverbinding, ook items toevoegen, labels scannen en zoeken. Back-ups wachten op een verbinding en halen de achterstand zelf in; niets wat je doet wordt tegengehouden terwijl ze wachten.',
    offlinePaired:
      'Zoeken en bladeren in wat deze telefoon het laatst heeft geladen kan zonder internet. Voor toevoegen en wijzigen is internet nodig.',
  },
  onboarding: {
    start: 'Beginnen',
    brand: 'Voorraad',
    title: 'Vind waar alles ligt',
    facts: [
      'Typ wat je je herinnert. Het antwoord is de plek waar het ligt.',
      'Voeg items toe in een paar seconden. Een plek kiezen kan later.',
      'Scan het label op een doos om te zien wat erin zit.',
    ],
    join: 'Aansluiten bij je huishouden',
    local: 'Deze telefoon los gebruiken',
    continue: 'Ga verder',
    back: 'Terug',
    joinedTitle: 'Je bent erbij',
    joinedBody: (household: string) => `Alles wat in ${household} is opgeslagen, staat nu op deze telefoon.`,
  },
  locations: {
    tab: 'Locaties',
    title: 'Locaties',
    count: (spaces: number) => n(spaces, 'locatie', 'locaties'),
    summary: (spaces: number, containers: number, items: number) =>
      `${list([n(spaces, 'locatie', 'locaties'), places(containers), n(items, 'item', 'items')])}.`,
    newLocation: 'Nieuwe locatie',
    opens: 'Opent de locatie',
    crumbA11y: (space: string) => `In ${space}. Opent de locatie.`,
    label: 'Locatie',
    pickerFilter: 'Opbergplek, locatie of code',
    pickerNoneBody: 'Maak er eerst een in een locatie.',
    pickerNoneAction: 'Nieuwe locatie…',
    searchPlaces: 'Locaties en opbergplekken',
    searchNoneBody: 'Probeer minder letters, de naam van een locatie of opbergplek, of de code op het label van een doos, zoals BOX-7K2M.',
    elsewhereHint: 'Toont elke locatie en opbergplek',
    goTo: 'Naar Locaties',
    noContainersBody: 'Opbergplekken zijn de dozen, lades en planken in deze locatie. Voeg de eerste toe en leg er dan items in.',
    gone: 'Deze locatie zit niet meer in het huishouden',
    presetA11y: (name: string) => `${name}. Maakt de locatie meteen aan.`,
    start: {
      title: 'Begin met een locatie',
      body: 'Een locatie is een kamer of plek waar je spullen bewaart, zoals een garage, een zolder of een keuken.',
      action: 'Maak je eerste locatie',
    },
    form: {
      newTitle: 'Nieuwe locatie',
      editTitle: 'Locatie bewerken',
      nameRequired: 'Geef de locatie een naam.',
      previewLabel: 'Zo ziet het eruit bij Locaties',
      previewNew: 'Nieuwe locatie',
      create: 'Locatie maken',
      delete: 'Locatie verwijderen…',
      deleteEmpty: 'Deze locatie is leeg.',
    },
  },
  // --- Thuis area: core (native/thuis.ts). Only core edits between these markers. ---
  thuis: {
    appName: 'Thuis',
    opening: 'Thuis openen…',
    ok: 'OK',
    signIn: {
      tagline: 'De spullen en retouren van je huishouden, op één plek.',
      button: 'Aanmelden',
      buttonHint: 'Opent de aanmeldpagina van je huishouden',
      invite: 'Een uitnodiging gekregen? Scan de QR-code.',
      legacySafe: 'Je voorraad op deze telefoon blijft bewaard. Je kunt hem na het aanmelden aan Thuis toevoegen.',
      sessionEnded: 'Je bent afgemeld. Meld je opnieuw aan om verder te gaan.',
      signingIn: 'Aanmelden…',
      unreachable: 'Thuis is niet bereikbaar. Controleer je verbinding.',
      tooManyTries: 'Te veel pogingen. Probeer het over een minuut opnieuw.',
      failed: {
        notInvited: 'Dit account hoort nog niet bij het huishouden. Vraag de persoon die Thuis beheert om een uitnodiging.',
        inviteInvalid: 'Deze uitnodiging is verlopen of al gebruikt. Vraag een nieuwe.',
        accountDisabled: 'Dit account staat uit. Vraag het aan de persoon die Thuis beheert.',
        accountInUse: 'Deze passkey hoort bij iemand anders in het huishouden.',
        wrongAccount: 'Je hebt je aangemeld met een ander account dan waarvoor de uitnodiging was.',
        accessDenied: 'Aanmelden is geannuleerd.',
        expired: 'Aanmelden duurde te lang. Probeer het opnieuw.',
        signInFailed: 'Aanmelden is niet gelukt. Probeer het opnieuw.',
        temporarilyUnavailable: 'Thuis kan je nu niet aanmelden. Probeer het over een paar minuten opnieuw.',
      },
    },
    invite: {
      scanTitle: 'Scan de uitnodiging',
      cameraBody: 'Richt de camera op de QR-code van je uitnodiging.',
      notAnInvite: 'Deze QR-code is geen uitnodiging voor Thuis.',
      switchTitle: 'Eerst afmelden?',
      switchBody: (name: string) => `${name} is aangemeld op deze telefoon. Om met deze uitnodiging mee te doen, wordt ${name} eerst afgemeld.`,
      switchConfirm: 'Afmelden en doorgaan',
    },
    passkey: {
      title: 'Passkey toevoegen',
      body: 'Voeg een passkey toe, zodat je je de volgende keer weer kunt aanmelden.',
      continue: 'Doorgaan',
      later: 'Later',
    },
    tabs: {
      home: 'Thuis',
    },
    home: {
      title: 'Thuis',
      notifications: 'Meldingen',
      noNotifications: 'Niets nieuws.',
      markAllRead: 'Alles als gelezen markeren',
      unread: 'Ongelezen',
      notificationsFailed: 'De meldingen konden niet worden geladen.',
      unreadCount: (count: number) => n(count, 'ongelezen melding', 'ongelezen meldingen'),
    },
    notifications: {
      printing: {
        jobPrinted: { title: 'Label afgedrukt', body: 'Je label ligt bij de printer.' },
        jobExpired: { title: 'Niet afgedrukt', body: 'De printer stond uit. Druk opnieuw af als hij aan staat.' },
        jobFailed: { title: 'Label niet afgedrukt', body: 'Kijk de printer na en probeer opnieuw.' },
      },
      returns: {
        dropOffDue: { title: 'Morgen afgeven', body: (display: string) => `${display}` },
        refundDue: { title: 'Terugbetaling morgen verwacht', body: (display: string) => `${display}` },
        refundDueYesterday: { title: 'Terugbetaling te laat', body: (display: string) => `${display} · gisteren verwacht` },
        refundOverdue: {
          title: 'Terugbetaling te laat',
          body: (display: string, daysLate: string) => `${display} · ${daysLate} dagen te laat`,
        },
      },
      identity: {
        personJoined: {
          title: (name: string) => `${name} doet mee met Thuis`,
          body: 'Voor het eerst aangemeld.',
        },
      },
      system: {
        backupFailed: {
          title: 'Back-up mislukt',
          body: (job: string) => `De ${job} is niet voltooid.`,
          bodyCheck: 'De back-upcontrole heeft een probleem gevonden.',
          bodyRestoreTest: 'De wekelijkse hersteltest is niet gelukt.',
        },
        backupOverdue: {
          title: 'Back-up te laat',
          body: (job: string, hours: string) => `Er is in de afgelopen ${hours} uur geen ${job} voltooid.`,
        },
        backupRecovered: {
          title: 'Back-ups werken weer',
          body: (job: string) => `De ${job} werkt weer.`,
        },
        storageLow: {
          title: 'Opslag bijna vol',
          body: 'Minder dan 10% van de opslag voor bestanden is vrij.',
        },
        storageRecovered: {
          title: 'Opslag is weer in orde',
          body: 'Er is weer genoeg vrije opslag voor bestanden.',
        },
        jobs: {
          dump: 'databaseback-up',
          predump: 'back-up voor de update',
          offsite: 'externe back-up',
          check: 'back-upcontrole',
          restoreTest: 'hersteltest',
          other: 'back-up',
        },
        details: 'Open de beheerpagina op een computer voor meer details.',
      },
      unknown: 'Er is iets dat je aandacht vraagt',
    },
    spaces: {
      mySpaces: 'Mijn ruimtes',
      allSpaces: 'Alle ruimtes',
      allSpacesHint: 'Ook de persoonlijke ruimtes van anderen.',
      viewOnly: 'Alleen bekijken',
      switcher: 'Ruimtes',
      showing: (name: string) => `${name} wordt getoond`,
      gone: (name: string) => `${name} is niet meer beschikbaar. Mijn ruimtes wordt getoond.`,
    },
    offline: 'Je bent offline. Je ziet wat er op deze telefoon staat.',
    needsInternet: 'Hiervoor is internet nodig. Probeer het opnieuw als je online bent.',
    account: {
      title: 'Account',
      button: (name: string) => `Account, ${name}`,
      spaces: 'Ruimtes',
      admin: 'Beheert Thuis',
      roles: {
        owner: 'Eigenaar',
        editor: 'Kan bewerken',
        viewer: 'Alleen bekijken',
      },
      until: (date: string) => `Tot ${date}`,
      sessions: 'Sessies',
      passkeys: 'Passkeys',
      passkeysHint: 'Voeg passkeys toe of beheer de passkeys waarmee je je aanmeldt',
      privacy: 'Privacy',
      oldBackupCode: 'Je oude back-upcode',
      oldBackupCodeBody: 'Geef deze code aan de persoon die Thuis beheert, zodat je oude back-up kan worden overgezet.',
      copy: 'Kopiëren',
      joinInvite: 'Meedoen met een uitnodiging',
      signOut: 'Afmelden',
      signOutTitle: 'Afmelden?',
      signOutBody: 'De kopie op deze telefoon wordt verwijderd. Alles blijft in Thuis.',
      unsent: (count: number) =>
        `${n(count, 'item is', 'items zijn')} nog niet verstuurd. Ze blijven op deze telefoon en worden verstuurd als je je weer aanmeldt.`,
      version: (version: string) => `Thuis ${version}`,
    },
    sessions: {
      title: 'Sessies',
      thisPhone: 'Deze telefoon',
      browser: 'Webbrowser',
      app: 'Telefoon of tablet',
      lastUsed: (when: string) => `Laatst gebruikt ${when}`,
      signOut: 'Afmelden',
      signOutTitle: (name: string) => `${name} afmelden?`,
      signOutBody: 'Daar moet je je opnieuw aanmelden om Thuis te gebruiken.',
      footer: 'Deze telefoon meld je af via Account.',
      loadFailed: 'De sessies konden niet worden geladen.',
    },
    privacy: {
      title: 'Privacy',
      intro: 'Wat Thuis bewaart, en waar.',
      homeTitle: 'Bewaard door je huishouden',
      homeBody: 'De spullen, foto’s, retourlabels en bedragen van je huishouden staan op de eigen Thuis-server van het huishouden, die iemand in je huishouden beheert.',
      phoneTitle: 'Een kopie op deze telefoon',
      phoneBody: 'Deze telefoon bewaart een kopie, zodat Thuis snel opent en offline werkt. De kopie wordt verwijderd als je je afmeldt.',
      labelsTitle: 'Retourlabels',
      labelsBody: 'Op retourlabels staan namen en adressen. Ze blijven op de Thuis-server van je huishouden.',
      photosTitle: 'Fotosuggesties',
      photosBody: 'Als je om een suggestie vraagt, gaat de foto via de Thuis-server van je huishouden naar de herkenningsdienst die je huishouden heeft ingesteld.',
      trackingTitle: 'Geen tracking',
      trackingBody: 'Niets wordt gebruikt voor advertenties of tracking.',
    },
    routing: {
      returnsOff: 'Retourlabels staan niet aan voor jou. Vraag het aan de persoon die Thuis beheert.',
    },
    problems: {
      unauthenticated: 'Je bent afgemeld. Meld je opnieuw aan om verder te gaan.',
      forbidden: 'Dat kan hier niet.',
      notFound: 'Dit is verwijderd.',
      conflict: 'Dit kan nu niet.',
      preconditionFailed: 'Dit is op een ander apparaat gewijzigd. Dit is de nieuwste versie.',
      payloadTooLarge: 'Dit bestand is te groot.',
      unsupportedMediaType: 'Dit soort bestand kan hier niet worden gebruikt.',
      invalid: 'Hier klopt iets niet. Kijk het na en probeer opnieuw.',
      tooManyRequests: 'Te veel pogingen. Probeer het over een minuut opnieuw.',
      unavailable: 'Thuis is nu niet bereikbaar.',
      internal: 'Er ging iets mis. Probeer het opnieuw.',
    },
  },
  // --- end core ---
  // --- Thuis area: inventory (native/inventory.ts). Only inventory edits between these markers. ---
  inventory: {
    tabTitle: 'Voorraad',
    offline: {
      title: 'Je bent offline',
      body: 'Hiervoor heb je internet nodig. Probeer het opnieuw als je online bent.',
    },
    refused: {
      title: 'Dat lukte niet',
      dropZone: 'De wachtrij kun je niet aanpassen.',
      tooManyPhotos: 'Een item kan hoogstens 20 foto’s hebben.',
      restoreContainer: 'Zet eerst de opbergplek terug.',
      noSpace: 'Je kunt in geen enkele ruimte iets toevoegen.',
      containerGone: 'Deze opbergplek is verwijderd. Kies een andere.',
    },
    problems: {
      keyReused: 'Dit item is misschien al toegevoegd.',
      syncRestart: 'Het bijwerken van de voorraad moest opnieuw beginnen. Trek omlaag om het opnieuw te proberen.',
      recognize: {
        notConfigured: 'Fotosuggesties zijn niet ingesteld op deze server.',
        busy: 'Fotosuggesties zijn even druk. Probeer het over een minuut opnieuw.',
        notWorking: 'Fotosuggesties werken nu niet.',
        timeout: 'De suggestie duurde te lang. Probeer het opnieuw.',
        tooMany: 'Dat zijn veel suggesties in korte tijd. Probeer het later opnieuw.',
        photoTooLarge: 'De foto is groter dan 5 MB.',
        photoType: 'Stuur de foto als JPEG, PNG, WebP of GIF.',
        photoEmpty: 'De foto is leeg.',
        photoCutOff: 'De foto kwam niet helemaal aan. Probeer het opnieuw.',
        hintTooLong: 'De naam mag hoogstens 80 tekens lang zijn.',
      },
    },
    drafts: {
      waiting: 'Wacht op internet',
      sending: 'Versturen…',
      check: 'Dit item is misschien al toegevoegd.',
      refused: 'Niet toegevoegd',
      count: (count: number) => `${n(count, 'item wacht', 'items wachten')} op internet`,
      checkHint: 'Staat het al in de lijst? Verwijder dan dit exemplaar. Zo niet, verstuur het toch.',
      refusedHint: 'Verplaats het naar een andere opbergplek, probeer het opnieuw of verwijder het.',
      sendAnyway: 'Toch versturen',
      tryAgain: 'Opnieuw proberen',
      unavailable: 'Er is geen plek op deze telefoon om nieuwe items te bewaren. Maak wat ruimte vrij en open Thuis daarna opnieuw.',
    },
    camera: {
      captureBody: 'Foto’s van items worden in Thuis bewaard voor de mensen in deze ruimte, niet in je fotobibliotheek.',
      offBodySettings: 'Zet die aan in Instellingen.',
      didNotStart: 'De camera is niet gestart. Sluit en probeer het opnieuw.',
    },
    into: {
      label: (space: string) => `Naar: ${space}`,
      title: 'Nieuwe dingen toevoegen aan',
    },
    where: {
      thuis: 'In Thuis, met een kopie op deze telefoon',
      offline: 'Offline · je ziet wat op deze telefoon staat',
    },
    sections: {
      label: 'Onderdelen van de voorraad',
      addHint: 'Houd ingedrukt voor Snelfoto.',
      overview: 'Start',
    },
    sync: {
      failed: 'De voorraad kon niet bijgewerkt worden. Je ziet wat op deze telefoon staat.',
      updated: 'Laatst bijgewerkt',
    },
    moveSpace: {
      action: 'Naar een andere ruimte verplaatsen',
      title: 'Naar welke ruimte?',
      done: (space: string) => `Verplaatst naar ${space}`,
    },
    settingsRow: 'Voorraadinstellingen',
    onboarding: {
      server: 'Je spullen staan in Thuis, gedeeld met de mensen in elke ruimte.',
      offline: 'Deze telefoon bewaart een kopie, zodat je ook zonder internet kunt opzoeken waar iets ligt.',
      quickSnap: 'Snelfoto: maak nu de foto’s, vul de details later aan.',
      labels: 'Print een label voor een doos. Scan het om te zien wat erin zit.',
    },
    homeCard: {
      title: 'Onlangs toegevoegd',
      empty: 'Nog niets toegevoegd',
      showAll: 'Naar de voorraad',
    },
    importOffer: {
      title: 'Zet wat op deze telefoon staat in Thuis',
      body: 'Op deze telefoon staat nog de voorraad van vóór Thuis. Voeg die toe, zodat iedereen in je huishouden ze kan vinden.',
      accountRow: 'De voorraad van deze telefoon toevoegen',
      screenTitle: 'Voorraad van deze telefoon',
      places: 'Locaties',
      containers: 'Opbergplekken',
      items: 'Items',
      photos: 'Foto’s',
      space: 'Toevoegen aan',
      pairedHome: 'Deze telefoon deelde de voorraad van het huishouden, dus die gaat naar Home.',
      add: 'Toevoegen aan Thuis',
      notNow: 'Niet nu',
      adding: 'Bezig met toevoegen…',
      tryAgain: 'Opnieuw proberen',
      failed: 'Niet alles is toegevoegd. Probeer het opnieuw: niets wordt twee keer toegevoegd.',
      reportTitle: 'Toegevoegd aan Thuis',
      addedItems: (count: number) => `${items(count)} toegevoegd`,
      addedContainers: (count: number) => `${n(count, 'opbergplek', 'opbergplekken')} toegevoegd`,
      addedPlaces: (count: number) => `${n(count, 'locatie', 'locaties')} toegevoegd`,
      unchanged: (count: number) => `${n(count, 'ding stond', 'dingen stonden')} al in Thuis`,
      shortCodes: (count: number) =>
        `${n(count, 'opbergplek kreeg een nieuwe labelcode', 'opbergplekken kregen een nieuwe labelcode')} omdat de oude al in gebruik was.`,
      newCode: (name: string, code: string) => `${name}: ${code}`,
      notAdded: (count: number) => `${n(count, 'ding is', 'dingen zijn')} niet toegevoegd`,
      skipped: {
        elsewhere: 'Staat al in een andere ruimte',
        deleted: 'Intussen verwijderd in Thuis',
        parentMissing: 'De locatie of opbergplek ontbreekt',
        invalid: 'Niet geldig',
        tokenInUse: 'Het label hoort al bij een andere opbergplek',
        containerHasLabel: 'De opbergplek heeft al een label',
      },
      photosMissing: (count: number) =>
        count === 1
          ? '1 foto staat niet op deze telefoon. Misschien zit die in je oude back-up: vraag wie Thuis beheert om hem over te zetten.'
          : `${count} foto’s staan niet op deze telefoon. Misschien zitten ze in je oude back-up: vraag wie Thuis beheert om ze over te zetten.`,
      photosRefused: (count: number) =>
        count === 1
          ? '1 foto kon niet worden toegevoegd: het bestand op deze telefoon is beschadigd of te groot.'
          : `${count} foto’s konden niet worden toegevoegd: de bestanden op deze telefoon zijn beschadigd of te groot.`,
      unreadable: 'De voorraad op deze telefoon kon niet worden gelezen. Er is niets aan veranderd. Probeer het nu opnieuw, of later via Account.',
      noSpace: 'Er is nog geen ruimte waaraan je iets mag toevoegen. Vraag wie Thuis beheert of je dingen aan Home mag toevoegen en probeer het dan opnieuw.',
      done: 'Klaar',
    },
  },
  // --- end inventory ---
  // --- Thuis area: returns (native/returns.ts). Only returns edits between these markers. ---
  returns: {
    tabTitle: 'Retouren',
    dateLocale: 'nl_BE',

    list: {
      title: 'Retouren',
      add: 'Retour toevoegen',
      importLabel: 'Label importeren',
      withoutLabel: 'Zonder label',
      filter: 'Tonen',
      filters: {
        open: 'Open',
        late: 'Te laat',
        done: 'Klaar',
        all: 'Alle',
      },
      emptyTitle: 'Nog geen retouren',
      emptyHint: 'Deel een retourlabel met Thuis of tik op +.',
      emptyHintViewer: 'Retouren in je ruimtes verschijnen hier.',
      noOpen: 'Geen open retouren',
      noLate: 'Niets is te laat',
      noLateHint: 'Elke terugbetaling heeft nog tijd.',
      noDone: 'Nog niets klaar',
      loadFailed: 'De retouren konden niet worden geladen.',
      loadMoreFailed: 'Meer retouren konden niet worden geladen. Tik om opnieuw te proberen.',
      lastUpdated: (when: string) => `Bijgewerkt ${when}`,
      dropHere: 'Zet het label hier neer',
      noShop: 'Nog geen winkel',
      amountUnknown: 'Bedrag niet bekend',
      deleted: 'De retour is verwijderd.',
      undo: 'Ongedaan maken',
    },

    summary: {
      title: 'Geld dat nog moet komen',
      nothingWaiting: 'Er staat niets open.',
      fromReturns: (count: number) => `van ${n(count, 'retour', 'retouren')}`,
      noAmountYet: (count: number) =>
        count === 1 ? '1 retour heeft nog geen bedrag' : `${count} retouren hebben nog geen bedrag`,
      fromReturnsAndNoAmount: (count: number, without: number) =>
        `van ${n(count, 'retour', 'retouren')} · nog ${without} ${without === 1 ? 'heeft' : 'hebben'} geen bedrag`,
      lateMoney: (amount: string, count: number) =>
        count === 1 ? `${amount} daarvan is te laat, bij 1 retour.` : `${amount} daarvan is te laat, bij ${count} retouren.`,
      toDropOff: (count: number) => `${n(count, 'pakje', 'pakjes')} om af te geven.`,
      dropOffSoon: (count: number) =>
        count === 1 ? 'Daarvan moet er 1 binnen twee dagen weg.' : `Daarvan moeten er ${count} binnen twee dagen weg.`,
      firstDropOff: (day: string) => `Het eerste uiterlijk ${day}.`,
      waitingIn: (amount: string, count: number) => `${amount} staat open bij ${n(count, 'retour', 'retouren')}`,
      openReturns: (count: number) => `${n(count, 'open retour', 'open retouren')}`,
      show: 'Retouren tonen',
    },

    status: {
      imported: 'Nog niet afgedrukt',
      printed: 'Afgedrukt',
      droppedOff: 'Afgegeven',
      partlyRefunded: 'Deels terugbetaald',
      disputed: 'Betwist',
      refunded: 'Terugbetaald',
      cancelled: 'Geannuleerd',
      refundLate: 'Terugbetaling te laat',
    },

    due: {
      daysLate: (count: number) => (count === 1 ? 'Terugbetaling 1 dag te laat' : `Terugbetaling ${count} dagen te laat`),
      refundDue: (day: string) => `Terugbetaling uiterlijk ${day}`,
      dropOffBy: (day: string) => `Afgeven uiterlijk ${day}`,
      dropOffPassed: (day: string) => `Afgeefdag voorbij (${day})`,
      refunded: (day: string) => `Terugbetaald ${day}`,
      cancelled: (day: string) => `Geannuleerd ${day}`,
    },

    days: {
      today: 'vandaag',
      tomorrow: 'morgen',
      yesterday: 'gisteren',
    },

    detail: {
      handledBy: (name: string) => `geregeld door ${name}`,
      gone: 'Deze retour is er niet meer.',
      loadFailed: 'Deze retour kon niet worden geladen.',
      more: 'Meer',
      edit: 'Gegevens wijzigen',
      delete: 'Retour verwijderen',
      deleteTitle: 'Deze retour verwijderen?',
      deleteText: 'Hij verdwijnt uit elke lijst. Je kunt het meteen daarna ongedaan maken.',
      details: 'Gegevens',
      space: 'Ruimte',
      trackParcel: 'Volg het pakje',
      money: 'Geld',
      expected: 'Verwacht terug',
      received: 'Ontvangen',
      stillWaiting: 'Nog te ontvangen',
      refundDueLine: (day: string, days: number) =>
        `De terugbetaling moet uiterlijk ${day} binnen zijn (${days} dagen na de retouraanvraag, of na de afgeefdag als die later is).`,
      refundWasDueLine: (day: string, days: number) =>
        `De terugbetaling had ${day} binnen moeten zijn (${days} dagen na de retouraanvraag, of na de afgeefdag als die later is).`,
      refundDueAfterDropOff: (days: number) =>
        `De terugbetaling moet binnen ${days} dagen na de retouraanvraag komen, geteld vanaf het moment dat het pakje is afgegeven.`,
    },

    fields: {
      title: 'Naam',
      shop: 'Winkel',
      order: 'Bestelnummer',
      tracking: 'Trackingnummer',
      carrier: 'Vervoerder',
      expected: 'Verwacht bedrag terug',
      requestedOn: 'Retour aangevraagd op',
      dropOffBy: 'Afgeven uiterlijk',
      refundDays: 'Terugbetaling binnen (dagen)',
      droppedOffOn: 'Afgegeven op',
      refundedOn: 'Laatst geld ontvangen op',
      notes: 'Notities',
    },

    carriers: {
      none: 'Niet bekend',
      other: 'Andere vervoerder',
      bpost: 'bpost',
      postnl: 'PostNL',
      dhl: 'DHL',
      dpd: 'DPD',
      gls: 'GLS',
      ups: 'UPS',
      fedex: 'FedEx',
    },

    label: {
      title: 'Label',
      previewA11y: 'Het label precies zoals het wordt afgedrukt',
      none: 'Nog geen label',
      noneHint: 'Voeg het label toe dat de winkel stuurde.',
      edit: 'Label bewerken',
      addNew: 'Nieuw label toevoegen',
      previewFailed: 'Het label kan nu niet worden getoond.',
    },

    print: {
      print: 'Afdrukken',
      printAgain: 'Opnieuw afdrukken',
      sendAgain: 'Opnieuw versturen',
      sent: 'Naar de printer gestuurd.',
      againPrintedTitle: 'Opnieuw afdrukken?',
      againSentTitle: 'Opnieuw versturen?',
      printedJustNow: 'Dit label is minder dan een minuut geleden afgedrukt. Opnieuw afdrukken?',
      printedMinutesAgo: (count: number) =>
        count === 1
          ? 'Dit label is 1 minuut geleden afgedrukt. Opnieuw afdrukken?'
          : `Dit label is ${count} minuten geleden afgedrukt. Opnieuw afdrukken?`,
      sentJustNow: 'Dit label is minder dan een minuut geleden naar de printer gestuurd en is er nog niet uit. Opnieuw versturen?',
      sentMinutesAgo: (count: number) =>
        count === 1
          ? 'Dit label is 1 minuut geleden naar de printer gestuurd en is er nog niet uit. Opnieuw versturen?'
          : `Dit label is ${count} minuten geleden naar de printer gestuurd en is er nog niet uit. Opnieuw versturen?`,
      computerOff: 'De computer van de printer staat uit. Het label wordt afgedrukt zodra hij terug is.',
      printerOff: 'De printer staat uit. Het label wordt afgedrukt zodra hij aangaat.',
      notSetUp: 'Er is nog geen labelprinter ingesteld.',
      closed: 'Deze retour is afgesloten, dus het label wordt niet meer afgedrukt.',
      lastPrint: 'Laatste afdruk',
      states: {
        submitting: 'Wordt naar de printer gestuurd',
        queued: 'Wacht op de printer',
        sent: 'Wordt afgedrukt',
        printed: 'Afgedrukt',
        failed: 'Niet afgedrukt',
        expired: 'Niet afgedrukt: de printer stond uit.',
        cancelled: 'Geannuleerd',
      },
    },

    actions: {
      title: 'Wat er daarna gebeurde',
      nothing: 'Voor deze retour is er niets meer te doen.',
      dropOff: 'Afgegeven',
      refund: 'Geld ontvangen',
      dispute: 'Betwisten',
      cancel: 'Retour annuleren',
      reopen: 'Heropenen',
      save: 'Bewaren',
      close: 'Annuleren',
    },

    dropOff: {
      title: 'Afgegeven',
      text: 'De dag waarop je het pakje afgaf. Voeg een foto van het bewijs toe als je er een hebt.',
      day: 'Dag',
      receipt: 'Afgiftebewijs (optioneel)',
      receiptHint: 'Een foto of een pdf.',
      done: 'Gemarkeerd als afgegeven.',
    },

    refund: {
      title: 'Geld ontvangen',
      text: 'Hoeveel de winkel terugbetaalde, en wanneer. Deelbetalingen worden opgeteld.',
      amount: 'Bedrag',
      day: 'Dag',
      waitingHint: (amount: string) => `nog ${amount} te ontvangen`,
      done: 'Het geld is genoteerd.',
    },

    dispute: {
      title: 'Terugbetaling betwisten',
      text: 'Als de winkel niet of te weinig betaalt. Herinneringen stoppen tot je geld als ontvangen markeert.',
      note: 'Notitie (optioneel)',
      confirm: 'Betwisten',
      done: 'Gemarkeerd als betwist.',
    },

    cancel: {
      title: 'Deze retour annuleren?',
      text: 'Als je het artikel toch houdt. Je kunt de retour later heropenen.',
      note: 'Notitie (optioneel)',
      confirm: 'Retour annuleren',
      keep: 'Open laten',
      done: 'De retour is geannuleerd. Je kunt hem hieronder heropenen.',
    },

    reopen: {
      done: 'De retour is weer open.',
    },

    receipt: {
      title: 'Afgiftebewijs',
      open: 'Bewijs openen',
      remove: 'Verwijderen',
      removeTitle: 'Bewijs verwijderen?',
      removeText: 'Het bewijs wordt van deze retour gehaald.',
      add: 'Bewijs toevoegen',
      none: 'Geen bewijs toegevoegd.',
      added: 'Het bewijs is toegevoegd.',
      removed: 'Het bewijs is verwijderd.',
      camera: 'Maak een foto',
      photos: 'Kies een foto',
      files: 'Kies een bestand',
      chosen: 'Bewijs toegevoegd. Het wordt verstuurd als je bewaart.',
      discard: 'Bewijs weghalen',
      openFailed: 'Het bewijs kan nu niet worden geopend.',
      photoFileName: 'Afgiftebewijs',
      unusable: 'Dit bestand kan geen bewijs zijn. Gebruik een foto of een pdf van hoogstens 20 MB.',
    },

    timeline: {
      title: 'Wat er gebeurde',
      system: 'Thuis',
      someone: 'Iemand',
      imported: 'Label geüpload',
      created: 'Retour toegevoegd',
      labelAdded: 'Nieuw label toegevoegd',
      cropChanged: 'Kader verplaatst',
      printRequested: 'Label naar de printer gestuurd',
      printed: 'Het label kwam uit de printer',
      printFailed: 'Het label werd niet afgedrukt',
      droppedOff: (day: string) => `Pakje afgegeven (${day})`,
      refunded: (amount: string) => `${amount} ontvangen: alles`,
      partlyRefunded: (amount: string) => `${amount} ontvangen`,
      disputed: 'Terugbetaling betwist',
      cancelled: 'Retour geannuleerd',
      reopened: 'Retour heropend',
      edited: 'Gegevens gewijzigd',
      reminderDropOff: 'Herinnerd: morgen afgeven',
      reminderRefundDue: 'Herinnerd: de terugbetaling moet er morgen zijn',
      reminderRefundLate: 'Herinnerd: de terugbetaling is te laat',
      reminder: 'Herinnering gestuurd',
      showMore: 'Meer tonen',
    },

    edit: {
      title: 'Wijzigen',
      save: 'Bewaren',
      close: 'Annuleren',
      saved: 'Bewaard.',
      expectedHint: 'Zoals 59,95. Laat leeg als je het nog niet weet.',
      dropOffByFromShop: 'Volgens de afgeefdagen van de winkel: de dag schuift mee als de winkel of de aanvraagdag verandert. Kies een andere dag om er een vast te zetten.',
      hasDropOffBy: 'Uiterste afgeefdag',
      refundDaysHint: (days: number) => `Laat leeg voor die van de winkel: ${days} dagen na de retouraanvraag.`,
      discardTitle: 'Je wijzigingen weggooien?',
      discard: 'Weggooien',
      keepEditing: 'Verder wijzigen',
    },

    input: {
      amountInvalid: 'Typ een bedrag zoals 59,95.',
      amountZero: 'Typ een bedrag boven nul.',
      daysInvalid: 'Gebruik een aantal dagen van 1 tot 365.',
      titleEmpty: 'Geef de retour een naam.',
    },

    newCase: {
      title: 'Nieuwe retour',
      create: 'Toevoegen',
      close: 'Annuleren',
      space: 'Waar komt deze retour?',
      spaceHint: 'Thuis onthoudt je keuze voor de volgende retour.',
      personal: 'Alleen jij',
      shared: 'Gedeeld',
    },

    shops: {
      title: 'Winkels',
      lead: 'Hoe lang elke winkel nodig heeft om terug te betalen, en de labelposities die Thuis onthoudt.',
      accountRow: 'Winkels',
      refundWithin: 'Terugbetaling binnen',
      dropOffWithin: 'Afgeven binnen',
      daysSuffix: 'dagen',
      usualDays: (days: number) => `Leeg: de gewone ${days} dagen.`,
      noDropOffLimit: 'Leeg: geen afgeefdag.',
      hint: 'Dagen tellen vanaf de dag van de retouraanvraag. Een wijziging verschuift ook de dagen van open retouren, behalve als een retour zijn eigen heeft.',
      none: 'Nog geen winkels',
      noneHint: 'Een winkel wordt toegevoegd zodra een retour hem noemt.',
      openReturns: (count: number) => n(count, 'open retour', 'open retouren'),
      save: 'Bewaren',
      saved: 'Bewaard.',
      loadFailed: 'De winkels konden niet worden geladen.',
      positions: 'Bewaarde posities',
      positionsHint: 'Labels met een passende pagina openen met de bewaarde positie.',
      noPositions: 'Geen bewaarde posities',
      noPositionsHint: 'Zet “Onthoud deze positie” aan als je een label plaatst.',
      usedOnce: 'Eén keer gebruikt',
      usedTwice: 'Twee keer gebruikt',
      usedTimes: (count: number) => `${count} keer gebruikt`,
      notUsed: 'Nog niet gebruikt',
      lastUsed: (when: string) => `laatst ${when}`,
      printSize: (percent: string) => `Afdrukgrootte ${percent} %`,
      pageA4: 'A4',
      pageLetter: 'Letter',
      pageA5: 'A5',
      pageA6: 'A6',
      pageLabel: '4 × 6 inch',
      pageCm: (width: string, height: string) => `${width} × ${height} cm`,
      sideways: (page: string) => `${page}, liggend`,
      delete: 'Verwijderen',
      deleteTitle: (name: string) => `“${name}” verwijderen?`,
      deleteText: 'Het volgende label van deze winkel opent weer met een voorgesteld kader.',
      deleted: 'De positie is verwijderd.',
    },

    problems: {
      titleInvalid: 'Geef de retour een naam op één regel.',
      nameInvalid: 'Geef het een naam op één regel.',
      shopNameInvalid: 'Geef de winkel een naam op één regel.',
      tooLong: (max: string) => `Dat is te lang: hoogstens ${max} tekens.`,
      trackingInvalid: 'Dat is geen trackingnummer. Gebruik alleen letters en cijfers.',
      currencyInvalid: 'Dat is geen muntcode zoals EUR.',
      amountNegative: 'Een bedrag kan niet onder nul zijn.',
      amountNotPositive: 'Typ een bedrag boven nul.',
      amountTooLarge: 'Dat bedrag is te groot.',
      daysOutOfRange: (min: string, max: string) => `Gebruik een aantal dagen van ${min} tot ${max}.`,
      dayInFuture: 'Die dag is er nog niet. Kies vandaag of een eerdere dag.',
      setAndCleared: 'Een veld werd tegelijk gewijzigd en leeggemaakt. Probeer opnieuw.',
      currencyFixed: 'Er kwam al geld terug, dus de munt blijft zoals hij is.',
      ownerInvalid: 'Die persoon kan geen retouren regelen in deze ruimte.',
      personalOwner: 'Een retour in een persoonlijke ruimte wordt altijd door de eigenaar geregeld.',
      ownerAdminOnly: 'Alleen wie Thuis beheert, kan een retour aan iemand anders geven.',
      notDroppedOff: 'Het pakje is nog niet afgegeven, dus er is geen afgeefdag om te wijzigen.',
      notRefunded: 'Er kwam nog geen geld terug, dus er is geen dag om te wijzigen.',
      listRestart: 'De lijst is intussen veranderd. Ze wordt opnieuw van bovenaf geladen.',
      receiptMissing: 'Het bewijs is niet aangekomen. Voeg het opnieuw toe.',
      receiptOtherSpace: 'Het bewijs hoort bij een andere ruimte. Voeg het opnieuw toe.',
      receiptType: 'Een bewijs moet een foto of een pdf zijn.',
      receiptInUse: 'Dat bewijs is al gebruikt. Voeg er een nieuwe foto van toe.',
      shopExists: 'Er is al een winkel met die naam.',
      shopChanged: 'De winkel is intussen veranderd. Probeer opnieuw.',
      templateNeedsShop: 'Voeg eerst de winkel toe aan deze retour, zodat de positie ervoor kan worden onthouden.',
      alreadyRefunded: 'Deze retour is al terugbetaald.',
      alreadyDroppedOff: 'Dit pakje is al afgegeven.',
      alreadyDisputed: 'Deze terugbetaling is al betwist.',
      dropOffFirst: 'Geef het pakje eerst af voor je de terugbetaling betwist.',
      cancelled: 'Deze retour is geannuleerd. Heropen hem eerst.',
      stillOpen: 'Deze retour is nog open.',
      notAllowed: 'Dat kan nu niet met deze retour.',
      notDeleted: 'Deze retour is niet verwijderd.',
      closed: 'Deze retour is afgesloten, dus het label wordt niet meer afgedrukt.',
      noLabel: 'Voeg eerst een label toe.',
      labelChanged: 'Deze retour heeft nu een ander label. Druk opnieuw af om dat te versturen.',
      printInProgress: 'Het label is nog onderweg naar de printer. Probeer zo meteen opnieuw.',
      recentlyPrinted: 'Dit label is net afgedrukt.',
      copies: (min: string, max: string) => `Druk ${min} tot ${max} exemplaren af.`,
      printKey: 'De afdrukvraag was onvolledig. Probeer opnieuw.',
      printKeyReused: 'De afdrukvraag raakte verward met een andere. Probeer opnieuw.',
      noPrinter: 'Er is nog geen labelprinter ingesteld.',
      notCancellableSent: 'Dit label is al naar de printer gegaan.',
      notCancellablePrinted: 'Dit label is al afgedrukt.',
      notCancellableFailed: 'Dit label werd niet afgedrukt, dus er is niets te annuleren.',
      notCancellableExpired: 'Dit label werd niet op tijd afgedrukt en wordt niet meer afgedrukt.',
      notCancellableCancelled: 'Dit label was al geannuleerd.',
      notCancellable: 'Deze afdruk kan niet meer worden geannuleerd.',
    },
  },
  // --- end returns ---
  // --- Thuis area: label editor (native/labelEditor.ts). Only label editor edits between these markers. ---
  labelEditor: {
    title: 'Label importeren',

    sources: {
      lead: 'Voeg het retourlabel van de winkel toe: een pdf, een schermafbeelding of een foto van het papieren label.',
      files: 'Kies een bestand',
      photos: 'Kies een foto',
      camera: 'Maak een foto',
      pasteHint: 'Een label gekopieerd in Mail? Plak het hier.',
      pasteNothing: 'Er is geen pdf of afbeelding om te plakken.',
      photoFileName: 'Foto van label',
      pastedFileName: 'Geplakt label',
    },

    space: {
      title: 'Waar komt deze retour?',
      hint: 'Thuis onthoudt je keuze voor het volgende label.',
      personal: 'Alleen jij',
      shared: 'Gedeeld',
      none: 'Je kunt geen retouren toevoegen. Vraag het aan de persoon die Thuis beheert.',
    },

    upload: {
      uploading: 'Label uploaden…',
      alreadyImported: 'Dit bestand is al eerder geüpload. Dit is de retour ervan.',
      chooseAnother: 'Kies een ander bestand',
    },

    editor: {
      title: 'Plaats het label',
      lead: 'Schuif het kader over het label. Wat in het kader staat, wordt afgedrukt.',
      help: 'Sleep het kader om het te verplaatsen en knijp om de grootte te veranderen. Verschuif of zoom de pagina met twee vingers buiten het kader.',
      fit: 'Passend',
      actualSize: 'Ware grootte',
      rotate: 'Draaien',
      next: 'Volgende',
      printSize: (percent: string) => `Afdrukgrootte ${percent} %`,
      printSmaller: 'Kleiner afdrukken',
      printLarger: 'Groter afdrukken',
      wholePage: 'Toon de hele pagina',
      loadingPage: 'Pagina laden…',
      pageFailed: 'De pagina kan nu niet worden getoond.',
      page: (page: string, pages: string) => `Pagina ${page} van ${pages}`,
      pages: 'Pagina’s',
      fitFallback: 'Deze pagina kon niet worden bekeken. Het kader vult de pagina.',
      fitReason: {
        labelOutline: 'Het kader ligt op de rand van het label.',
        contentBounds: 'Het kader ligt rond wat op de pagina staat.',
        wholePage: 'Het kader vult de pagina.',
      },
      frame: 'Labelkader',
      frameHint: 'Veeg omhoog of omlaag om de afdrukgrootte te veranderen. Met meer acties verplaats je het kader.',
      moveUp: 'Omhoog',
      moveDown: 'Omlaag',
      moveLeft: 'Naar links',
      moveRight: 'Naar rechts',
      saving: 'Bewaren…',
      changedElsewhere: 'Dit label is op een ander toestel veranderd. Je kader staat er nog: tik op Volgende om het te bewaren.',
      discardTitle: 'Weggaan zonder het kader te bewaren?',
      discard: 'Weggaan',
      keepEditing: 'Verder aanpassen',
    },

    warnings: {
      smaller: 'Kleiner dan ware grootte. De streepjescode scant misschien niet.',
      lowResolution: 'De afbeelding kan wazig afdrukken.',
      extendsBeyondPage: 'Een deel van het kader valt buiten de pagina.',
      blank: 'Dit label is leeg. Kijk de pagina en het kader na.',
    },

    remember: {
      on: (shop: string) => `Onthoud deze positie voor ${shop}`,
      replace: (shop: string) => `Vervang de bewaarde positie voor ${shop}`,
      hint: (shop: string) => `Het volgende label van ${shop} opent hier.`,
      saved: (shop: string) => `${shop} heeft een bewaarde positie voor labels zoals dit.`,
      needsShop: 'Voeg de winkel toe aan deze retour om de positie te onthouden voor het volgende label.',
    },

    preview: {
      title: 'Bekijk het label',
      lead: 'Precies dit wordt afgedrukt.',
      loading: 'Label klaarmaken…',
      failed: 'Het label kan nu niet worden getoond.',
      image: 'Het label zoals het wordt afgedrukt',
      change: 'Kader aanpassen',
    },

    print: {
      print: 'Afdrukken',
      sending: 'Versturen…',
      done: 'Klaar',
    },

    share: {
      signIn: 'Open Thuis om je aan te melden.',
      signInAgain: 'Open Thuis om je opnieuw aan te melden.',
      oneFile: 'Deel één pdf of één afbeelding van een retourlabel.',
    },

    problems: {
      fileEmpty: 'Dit bestand is leeg.',
      fileNameInvalid: 'De naam van het bestand kan niet worden gelezen. Geef het bestand een andere naam en probeer het opnieuw.',
      uploadInterrupted: 'Het bestand is niet in één stuk aangekomen. Probeer het opnieuw.',
      fileTooLarge: 'Dit bestand is te groot (hoogstens 20 MB).',
      fileType: 'Thuis kan dit bestand niet gebruiken. Gebruik een pdf of een afbeelding van het label.',
      fileEncrypted: 'Deze pdf is beveiligd met een wachtwoord. Bewaar een kopie zonder wachtwoord en probeer het opnieuw.',
      fileUnreadable: 'Dit bestand kan niet worden geopend. Het is misschien beschadigd.',
      tooManyPages: (pages: string, max: string) => `Deze pdf heeft ${pages} pagina’s; labels mogen er hoogstens ${max} hebben.`,
      pageTooLarge: 'Deze pagina of afbeelding is te groot om af te drukken.',
      noSuchPage: 'Die pagina bestaat niet.',
      frameInvalid: 'Zo kan het kader niet worden afgedrukt. Tik op Passend en probeer het opnieuw.',
      previewSize: 'De pagina kan niet op deze grootte worden getoond.',
      renderTimeout: 'Dit bestand klaarmaken duurde te lang. Probeer het opnieuw.',
      renderBusy: 'Er worden nu veel labels klaargemaakt. Probeer het over een minuut opnieuw.',
      renderUnavailable: 'Dit label kan nu niet worden geopend. Probeer een afbeelding ervan, of probeer het later opnieuw.',
    },
  },
  // --- end label editor ---
};
