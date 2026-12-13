import { beforeEach, describe, expect, it, vi } from 'vitest';
import { notify } from './notice';
import { findFx, insName } from './store';

vi.mock('./notice', () => ({ notify: vi.fn() }));
// store pulls in the whole UI graph; only the lookup helpers matter here
vi.mock('./store', () => ({ S: {}, findFx: vi.fn(() => null), insName: vi.fn(() => '?') }));
const { pluginRestart } = vi.hoisted(() => ({ pluginRestart: vi.fn() }));
vi.mock('../api/backend', () => ({ be: () => ({ pluginRestart }) }));
import { _resetRtGuardState, noteRtGuard } from './rtGuard';

const lastMsg = () => vi.mocked(notify).mock.calls.at(-1)![0] as string;

describe('realtime guard notices', () => {
  beforeEach(() => { vi.clearAllMocks(); _resetRtGuardState(); });

  it('only syncs on the first frame — events from before the window opened are no surprise', () => {
    noteRtGuard(4, 2, 9);
    expect(notify).not.toHaveBeenCalled();
  });

  it('notices each rise of the shed counter, once', () => {
    noteRtGuard(0, 0, 0);
    noteRtGuard(1, 0, 0);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(lastMsg()).toContain('CPU budget');
    noteRtGuard(1, 0, 0);
    expect(notify).toHaveBeenCalledTimes(1);
    noteRtGuard(3, 0, 0);
    expect(notify).toHaveBeenCalledTimes(2);
  });

  it('puts both causes in one notice when both counters rise together', () => {
    noteRtGuard(0, 0, 0);
    noteRtGuard(1, 1, 42);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(lastMsg()).toContain('CPU budget');
    expect(lastMsg()).toContain('Bypass');
  });

  it('names the effect and its insert when it can find them', () => {
    vi.mocked(findFx).mockReturnValueOnce({ f: { type: 'eq' }, m: {} } as never);
    vi.mocked(insName).mockReturnValueOnce('Master');
    noteRtGuard(0, 0, 0);
    noteRtGuard(0, 1, 7);
    expect(lastMsg()).toContain('eq');
    expect(lastMsg()).toContain('Master');
  });

  it('notices a plugin-worker death, once, naming the instance when known', () => {
    vi.mocked(findFx).mockReturnValueOnce({ f: { type: 'plugin', plugin: { name: 'Crusher' } }, m: {} } as never);
    vi.mocked(insName).mockReturnValueOnce('Channel 2');
    noteRtGuard(0, 0, 0, 0, 0);
    noteRtGuard(0, 0, 0, 1, 7);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(lastMsg()).toContain('Crusher');
    noteRtGuard(0, 0, 0, 1, 7);
    expect(notify).toHaveBeenCalledTimes(1);
  });

  it('offers to restart the worker on a crash notice', () => {
    vi.mocked(findFx).mockReturnValueOnce({ f: { type: 'plugin', plugin: { name: 'Crusher' } }, m: {} } as never);
    vi.mocked(insName).mockReturnValueOnce('Channel 2');
    noteRtGuard(0, 0, 0, 0, 0);
    noteRtGuard(0, 0, 0, 1, 7);
    const actions = vi.mocked(notify).mock.calls.at(-1)![1]!;
    expect(actions).toHaveLength(1);
    actions[0].act();
    expect(pluginRestart).toHaveBeenCalledWith(7);
  });
});
