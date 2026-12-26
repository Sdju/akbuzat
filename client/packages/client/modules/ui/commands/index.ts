import { inject, onBeforeUnmount, provide, ref, type InjectionKey, type Ref } from "vue";
import {
  createCommandService,
  type CommandDefinition,
  type CommandService,
} from "@akbuzat/core/modules/commands/index.ts";

export interface CommandHost {
  service: CommandService;
  revision: Ref<number>;
}

export const commandHostKey: InjectionKey<CommandHost> = Symbol("akbuzat:command-host");

export function provideCommandHost(): CommandHost {
  const service = createCommandService();
  const revision = ref(0);
  service.subscribe(() => {
    revision.value += 1;
  });
  const host: CommandHost = { service, revision };
  provide(commandHostKey, host);
  return host;
}

export function useCommands() {
  const host = inject(commandHostKey);
  if (!host) throw new Error("CommandHost is not provided");
  const scope = host.service.createScope();
  onBeforeUnmount(() => scope.dispose());
  return {
    register: (def: CommandDefinition) => scope.register(def),
    run: (id: string, args?: Record<string, unknown>) => host.service.execute(id, args),
    list: () => {
      const _rev = host.revision.value;
      return _rev >= 0 ? host.service.list() : [];
    },
  };
}
