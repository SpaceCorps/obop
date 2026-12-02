import * as SecureStore from "expo-secure-store";

/**
 * The one door to expo-secure-store: the Android Keystore or the iOS Keychain. Rutsa keeps one item
 * there, the key of the database (`core/open-db.ts`), and deletes it only when the driver erases
 * the trips.
 *
 * The iOS class is `AFTER_FIRST_UNLOCK`: readable from the first unlock after the phone starts, so
 * a process started while the phone is locked (the location task) can still open the database. It
 * is not "this device only", unlike `mileage-app` (`src/native/keychain.ts`): there the trips are on
 * the server too, here the phone holds the only copy, and with this class the key may go with the
 * database into an encrypted backup of the iPhone or a transfer to a new one, so the trips can move
 * with them (which kinds of backup restore it on another iPhone is Apple's to decide). The texts
 * therefore never say on iOS that the trips stay on this phone only: they say that Rutsa keeps
 * them encrypted and sends them nowhere, and that a backup may hold them (`disclosure.body.ios`,
 * `error.database.erase.first`, `config/native-texts.ts`). On Android the option does nothing:
 * Keystore keys never leave the phone, and the app's backup is off (`app.config.ts`).
 */
export const keychain = {
  get: (name: string): Promise<string | null> => SecureStore.getItemAsync(name),
  set: (name: string, value: string): Promise<void> =>
    SecureStore.setItemAsync(name, value, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK,
    }),
  /** Only when the trips are erased (`eraseDatabase` in `database.ts`). */
  delete: (name: string): Promise<void> => SecureStore.deleteItemAsync(name),
};
