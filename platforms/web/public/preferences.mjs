const globalKey = 'sinopia:preferences:v1:global';
const bookKey = id => 'sinopia:preferences:v1:book:' + id;
const storage = () => (globalThis.window ?? globalThis).localStorage;

// Panel pixels. Missing edge values inherit the main Margins preset.
const edges = [2, 24, 48];
export const layoutChoices = {
  left: edges, right: edges, top: edges, bottom: edges,
  indent: [24, 48], paragraphGap: [12, 24],
};
export const layoutFlags = ['bold', 'hyphenate', 'justify'];

// Only persist presentation settings. The key identifies the scope.
function settings(value, reading = false) {
  // Older v1 records used the original Serif face and two-pixel inset.
  // Recover unknown choices independently without discarding size or theme.
  const { size, spacing, theme, face = 'serif', margin = 2 } = value ?? {};
  const knownFace = ['serif', 'sans'].includes(face);
  const knownMargin = edges.includes(margin);
  if (!reading && (!knownFace || !knownMargin)) return;
  if (Number.isFinite(size) && size >= 14 && size <= 34 &&
      ['0.18', '0.39', '0.64'].includes(spacing) &&
      ['paper', 'night', 'light'].includes(theme)) {
    const prefs = { size, spacing, theme, face: knownFace ? face : 'serif', margin: knownMargin ? margin : 2 };
    for (const [key, choices] of Object.entries(layoutChoices)) {
      if (choices.includes(value[key])) prefs[key] = value[key];
      else if (!reading && value[key] !== undefined) return;
    }
    for (const key of layoutFlags) {
      if (value[key] === true) prefs[key] = true;
      else if (!reading && value[key] !== undefined && value[key] !== false) return;
    }
    return prefs;
  }
}

export class Preferences {
  #defaults;
  #memory = new Map();

  constructor(defaults) {
    this.#defaults = settings(defaults) ?? settings({ size: 22, spacing: '0.39', theme: 'paper' });
  }

  get(id) {
    const override = id && this.#read(bookKey(id));
    const value = override || this.#read(globalKey) || this.#defaults;
    return { ...value, perBook: Boolean(override) };
  }

  save(id, preferences) {
    const value = settings(preferences);
    if (!value || typeof preferences.perBook !== 'boolean') return false;
    if (preferences.perBook) return Boolean(id) && this.#write(bookKey(id), value);

    if (!this.#write(globalKey, value)) {
      // Keep the previous durable override if its replacement did not save.
      if (id) this.#memory.set(bookKey(id), { value: null, pending: true });
      return false;
    }
    return !id || this.reset(id);
  }

  reset(id) {
    return Boolean(id) && this.#write(bookKey(id), null);
  }

  #read(key) {
    const cached = this.#memory.get(key);
    // A failed write or removal takes precedence over stale storage.
    if (cached?.pending) return cached.value;
    let raw;
    try {
      raw = storage().getItem(key);
    } catch {
      return cached?.value;
    }
    this.#memory.delete(key);
    // Bound parsing even if another tab or an older build wrote the record.
    if (!raw || raw.length > 256) return;
    try {
      const value = settings(JSON.parse(raw), true);
      if (value) this.#memory.set(key, { value });
      return value;
    } catch {
      // Ignore malformed records without rewriting them during a read.
    }
  }

  #write(key, value) {
    try {
      if (value) storage().setItem(key, JSON.stringify(value));
      else storage().removeItem(key);
    } catch {
      this.#memory.set(key, { value, pending: true });
      return false;
    }
    if (value) this.#memory.set(key, { value });
    else this.#memory.delete(key);
    return true;
  }
}
