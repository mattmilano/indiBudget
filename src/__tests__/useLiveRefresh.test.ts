/**
 * A screen keeping up with what others change.
 *
 * The screen must re-read when told something changed, and when told it
 * missed too much to be told what; must not re-read under a form someone is
 * typing in, but must once they close it; and must forget what it holds the
 * moment whose budget it is showing changes.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';
import { effectScope, ref, type EffectScope } from 'vue';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
const newsCatchUp = vi.fn();
vi.mock('../services/api', () => ({
  newsCatchUp: (...a: unknown[]) => newsCatchUp(...a),
}));

const { useMultiUserStore } = await import('../stores/multiuser');
const { useLiveRefresh } = await import('../composables/useLiveRefresh');

/** Let watchers and the queued re-read run. */
async function settle() {
  await new Promise((r) => setTimeout(r, 0));
}

let scope: EffectScope;
function mount(options: Parameters<typeof useLiveRefresh>[1] = {}) {
  const refetch = vi.fn(async () => {});
  scope = effectScope();
  const live = scope.run(() => useLiveRefresh(refetch, options))!;
  return { refetch, live };
}

beforeEach(() => {
  setActivePinia(createPinia());
  newsCatchUp.mockReset();
});
afterEach(() => scope?.stop());

describe('useLiveRefresh', () => {
  it('re-reads when something changed', async () => {
    const { refetch } = mount();
    const multiuser = useMultiUserStore();
    multiuser.changeTick += 1;
    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it('answers a full-refresh request, then acknowledges it', async () => {
    const { refetch } = mount();
    const multiuser = useMultiUserStore();
    multiuser.needsFullRefresh = true;
    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
    expect(multiuser.needsFullRefresh).toBe(false);
  });

  it('a missed notification is covered when the host says to start over', async () => {
    const { refetch } = mount();
    const multiuser = useMultiUserStore();
    // The window was away too long: the change notices themselves are gone.
    newsCatchUp.mockResolvedValueOnce({ status: 'start_over', mark: { run: 'r2', seq: 0 } });
    await multiuser.catchUp();
    await settle();
    // Epoch, change tick and full refresh all moved together: one re-read.
    expect(refetch).toHaveBeenCalledTimes(1);
    expect(multiuser.needsFullRefresh).toBe(false);
  });

  it('a request raised before the screen opened is acknowledged by its first read', () => {
    const multiuser = useMultiUserStore();
    multiuser.needsFullRefresh = true;
    mount();
    expect(multiuser.needsFullRefresh).toBe(false);
  });

  it('waits while a form is open, and re-reads once it closes', async () => {
    const editing = ref(true);
    const { refetch } = mount({ busy: () => editing.value });
    const multiuser = useMultiUserStore();

    multiuser.changeTick += 1;
    multiuser.changeTick += 1;
    await settle();
    expect(refetch).not.toHaveBeenCalled();

    editing.value = false;
    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it('keeps a full-refresh request open until the deferred re-read runs', async () => {
    const editing = ref(true);
    const { refetch } = mount({ busy: () => editing.value });
    const multiuser = useMultiUserStore();

    multiuser.needsFullRefresh = true;
    await settle();
    expect(refetch).not.toHaveBeenCalled();
    expect(multiuser.needsFullRefresh).toBe(true);

    editing.value = false;
    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
    expect(multiuser.needsFullRefresh).toBe(false);
  });

  it('does nothing on closing a form when nothing changed meanwhile', async () => {
    const editing = ref(true);
    const { refetch } = mount({ busy: () => editing.value });
    editing.value = false;
    await settle();
    expect(refetch).not.toHaveBeenCalled();
  });

  it('forgets what it holds at once when the session changes, and re-reads even under a form', async () => {
    const held = ref(['the old budget']);
    const { refetch } = mount({ busy: () => true, clear: () => (held.value = []) });
    const multiuser = useMultiUserStore();

    newsCatchUp.mockResolvedValueOnce({
      status: 'notices',
      notices: [{ kind: 'people_changed' }],
      mark: { run: 'r', seq: 1 },
    });
    await multiuser.catchUp();
    // Before any re-render or re-read.
    expect(held.value).toEqual([]);

    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it('tells a reply from before the session changed', () => {
    const { live } = mount();
    const current = live.session();
    expect(current()).toBe(true);
    useMultiUserStore().sessionEpoch += 1;
    expect(current()).toBe(false);
    expect(live.session()()).toBe(true);
  });

  it('stops once the screen closes', async () => {
    const { refetch } = mount();
    scope.stop();
    useMultiUserStore().changeTick += 1;
    await settle();
    expect(refetch).not.toHaveBeenCalled();
  });

  it('a failed re-read is not an unhandled rejection', async () => {
    scope = effectScope();
    const refetch = vi.fn(async () => {
      throw new Error('denied');
    });
    scope.run(() => useLiveRefresh(refetch));
    useMultiUserStore().changeTick += 1;
    await settle();
    expect(refetch).toHaveBeenCalledTimes(1);
  });
});
