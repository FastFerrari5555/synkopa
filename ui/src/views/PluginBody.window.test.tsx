// The generic parameter list is windowed (FxWindow's PluginBody): a synth with thousands of
// parameters builds only the rows in view, so the settings view opens at once.
import { fireEvent, render, screen } from '@solidjs/testing-library';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { PluginParam } from '../api/types';
import { settle } from '../test/settle';

const N = 3000;
const params: PluginParam[] = Array.from({ length: N }, (_, i) => ({ id: 100 + i, name: 'Param ' + i, value: 0.5, def: 0.5, display: '50 %' }));
const fake = {
  pluginParams: vi.fn(async () => structuredClone(params)),
  pluginSetParam: vi.fn(async () => {}),
  appInfo: vi.fn(async () => ({ pluginEditors: true })),
};
vi.mock('../api/backend', async orig => ({ ...(await orig<typeof import('../api/backend')>()), be: () => fake }));

const { PluginBody } = await import('./FxWindow');
const { pulseLocate, clearLocate } = await import('../state/locate');

const rows = () => screen.queryAllByRole('slider') as HTMLInputElement[];
const names = () => rows().map(r => r.getAttribute('aria-label'));
/** The list's scroll box (the rows' block is as tall as every parameter). */
const box = () => rows()[0].closest('.vparam')!.parentElement!.parentElement!.parentElement as HTMLDivElement;
const scrollTo = (top: number) => { const b = box(); b.scrollTop = top; fireEvent.scroll(b); settle(); };

beforeEach(async () => {
  clearLocate();
  render(() => <PluginBody id={7} />);
  await vi.waitFor(() => expect(rows().length).toBeGreaterThan(0));
});

describe('PluginBody with thousands of parameters', () => {
  it('builds only the rows in view, in a block as tall as the whole list', () => {
    expect(rows().length).toBeLessThan(40);
    expect(names()[0]).toBe('Param 0');
    const block = rows()[0].closest('.vparam')!.parentElement!.parentElement as HTMLElement;
    expect(block.style.height).toBe(N * 30 + 'px');
  });

  it('scrolling brings the rows there, and a row that stays in view is the same element', () => {
    scrollTo(30 * 1500);
    expect(names()).toContain('Param 1500');
    expect(names()).not.toContain('Param 0');
    expect(rows().length).toBeLessThan(40);
    const kept = screen.getByRole('slider', { name: 'Param 1502' });
    scrollTo(30 * 1501);
    expect(screen.getByRole('slider', { name: 'Param 1502' })).toBe(kept);
  });

  it('the search still finds a parameter far down the list', async () => {
    expect(names()).not.toContain('Param 2999');
    fireEvent.input(screen.getByRole('textbox'), { target: { value: 'param 2999' } });
    settle();
    expect(names()).toEqual(['Param 2999']);
  });

  it('a located parameter scrolls into the window', async () => {
    expect(names()).not.toContain('Param 2000');
    pulseLocate({ kind: 'plugin', fxId: 7, paramId: 100 + 2000 });
    settle();
    await vi.waitFor(() => expect(names()).toContain('Param 2000'));
    expect(screen.getByRole('slider', { name: 'Param 2000' }).closest('.vparam')!.classList.contains('loc-pulse')).toBe(true);
    clearLocate();
  });
});
