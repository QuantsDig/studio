import type { MessageKey } from "./index";
/** The English of ja.earlierHomes.ts. Partial, as en.ts is. */
export const enEarlierHomes: Partial<Record<MessageKey, string>> = {
  "ehome.title": "The place of the earlier data cannot be decided",
  "ehome.body": "{n} data folders of apps with an earlier name were found, and it could not be decided which one belongs to this app, so the app started with a new place. If the earlier data is not visible, check these folders (they are in the same place as this app's data folder; on Windows, under %LOCALAPPDATA%):",
  "ehome.facts": "None of the folders was chosen, moved or deleted. This screen has nothing to choose with.",
  "ehome.end": "To stop showing this notice, delete only {note} in this app's data folder (named {own}), quit the app from its tray icon and start it again. The folders above do not need to be deleted. The notice also stops, from the next start, once the folders above that are still there (if you moved one elsewhere, for example) all have the same word after \"io.github.\" in their names. Either way the data stay in the new place: the app does not switch to any of the folders above.",
};
