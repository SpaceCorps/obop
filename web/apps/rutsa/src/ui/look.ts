import { PixelRatio } from "react-native";

/**
 * The look of Rutsa in one place: the colours the palette of `@obop/ui-native` does not have (the
 * system colours of iOS that the recording and the states use) and the sizes that more than one
 * component or screen shares. A size that one component alone uses stays next to it (the parts of
 * the switcher in `components/TabBar.tsx`).
 *
 * The app is dark (`App.tsx`), and these colours are those of the dark theme. The light theme of
 * stage 2 changes them here: a colour that differs by theme becomes a value of the theme's mode.
 */

// The colours.

/**
 * The red of recording: the circle and the square of the round button, a small Stop and the dot of
 * Recording.
 */
export const RECORD_RED = "#ff3b30";

/**
 * Delete trip: the red of recording at 80 % over the dark ground of the screens, as bright to the
 * eye as the square of Stop on its grey disc.
 */
export const DELETE_RED = "#cf3229";

/** The light ring round the round buttons of a recording, big and small. */
export const RING = "rgba(255, 255, 255, 0.4)";

/** The symbols of the round buttons of a recording: white in both themes. */
export const ON_FILL = "#ffffff";

/** The shadow under the switcher. */
export const SHADOW = "#000000";

/**
 * The dots of the states but Recording (which has the red of recording), brighter than the soft
 * colours of the theme, so they stand out on the dark card: the system colours of iOS in the dark.
 */
export const DOT_NEW = "#ffd60a";
export const DOT_ENDED = "#30d158";
export const DOT_PAUSED = "#c7c7cc";

// The sizes, in dp.

/**
 * The rounding of a card (the trip's screen, Manual add, Statistics, the lists), as the groups of
 * iOS Settings: that of the switcher with the record widget (`components/TabBar.tsx`).
 */
export const GROUP_RADIUS = 28;

/** The distance of the words of a card from its sides: that of the record widget. */
export const GROUP_INSET = 22;

/**
 * The thickness of the line between two rows of a card: a whole number of pixels, so every line is
 * as thick (1 dp is 2.625 pixels on many phones, drawn as 2 or 3 by where it falls).
 */
export const GROUP_LINE = PixelRatio.roundToNearestPixel(1);

/** The diameter of the big round button of a recording (Start, Stop, Resume). */
export const ROUND_SIZE = 72;

/** The size of a small round button of a recording; two and their gap are as high as the big one. */
export const ROUND_ICON_SIZE = 32;

/** The height of a button of the header, and so of the header. */
export const HEADER_BUTTON = 40;

/** The thickness of the line round the switcher. */
export const TAB_BAR_LINE = 1;
