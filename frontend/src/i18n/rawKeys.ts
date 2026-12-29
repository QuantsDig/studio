import { ja } from "./ja";

/** The keys of the words that a text holds as they are (a key shown where its words were meant): for the tests of a screen in English. */
export const rawKeysIn = (text: string): string[] => Object.keys(ja).filter(key => text.includes(key));
