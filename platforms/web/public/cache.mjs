// The Rust adapter supplies bounded slot numbers and verifies every record.
// Keep the default cache in this page. Only persist readable text on opt-in.
const preference = 'sinopia:keep-epub-text';
const prefix = 'sinopia:epub-cache:';
const previousPreference = 'rustle:keep-epub-text';
const previousPrefix = 'rustle:epub-cache:';

export class EpubCache {
  #memory = new Map();
  #storage;

  constructor(storage) {
    this.#storage = storage;
  }

  get persistent() {
    return (this.#storage?.getItem(preference) ??
      this.#storage?.getItem(previousPreference)) === 'yes';
  }

  set persistent(enabled) {
    const storage = this.#storage;
    if (enabled) {
      storage.setItem(preference, 'yes');
      for (const [slot, bytes] of this.#memory) this.#save(slot, bytes);
    } else {
      storage.removeItem(preference);
      storage.removeItem(previousPreference);
      this.#memory.clear();
      for (let i = storage.length - 1; i >= 0; i--) {
        const key = storage.key(i);
        if (key?.startsWith(prefix) || key?.startsWith(previousPrefix)) storage.removeItem(key);
      }
    }
  }

  read(slot) {
    const cached = this.#memory.get(slot);
    if (cached || !this.persistent) return cached;
    const value = this.#storage.getItem(prefix + slot) ?? this.#storage.getItem(previousPrefix + slot);
    if (!value || value.length > 8192) return;
    return Uint8Array.from(atob(value), c => c.charCodeAt(0));
  }

  write(slot, bytes) {
    // The WASM view is borrowed only for this call.
    this.#memory.set(slot, bytes.slice());
    if (this.persistent) this.#save(slot, bytes);
  }

  #save(slot, bytes) {
    this.#storage.setItem(prefix + slot, btoa(String.fromCharCode(...bytes)));
  }
}
