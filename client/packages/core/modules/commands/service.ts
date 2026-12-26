export interface CommandDefinition {
  id: string;
  title: string;
  description?: string;
  enabled?: () => boolean;
  run: (args?: Record<string, unknown>) => unknown;
}

export interface CommandDescriptor {
  id: string;
  title: string;
  description?: string;
  enabled: boolean;
}

export interface CommandScope {
  register(definition: CommandDefinition): () => void;
  dispose(): void;
}

export interface CommandService {
  createScope(): CommandScope;
  list(): CommandDescriptor[];
  describe(id: string): CommandDescriptor | undefined;
  execute(id: string, args?: Record<string, unknown>): Promise<unknown>;
  subscribe(listener: () => void): () => void;
}

export function createCommandService(): CommandService {
  const registry = new Map<string, CommandDefinition>();
  const listeners = new Set<() => void>();

  const notify = () => {
    for (const listener of listeners) listener();
  };

  return {
    createScope() {
      const owned = new Set<string>();
      return {
        register(definition) {
          registry.set(definition.id, definition);
          owned.add(definition.id);
          notify();
          return () => {
            if (registry.get(definition.id) === definition) {
              registry.delete(definition.id);
              owned.delete(definition.id);
              notify();
            }
          };
        },
        dispose() {
          let changed = false;
          for (const id of owned) {
            if (registry.delete(id)) changed = true;
          }
          owned.clear();
          if (changed) notify();
        },
      };
    },
    list() {
      return Array.from(registry.values(), (item) => ({
        id: item.id,
        title: item.title,
        description: item.description,
        enabled: item.enabled ? item.enabled() : true,
      }));
    },
    describe(id) {
      const item = registry.get(id);
      if (!item) return undefined;
      return {
        id: item.id,
        title: item.title,
        description: item.description,
        enabled: item.enabled ? item.enabled() : true,
      };
    },
    async execute(id, args) {
      const item = registry.get(id);
      if (!item) throw new Error(`Неизвестная команда: ${id}`);
      if (item.enabled && !item.enabled()) throw new Error(`Команда недоступна: ${id}`);
      return await item.run(args);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
