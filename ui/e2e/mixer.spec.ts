import { centre, drag, engine, expect, MOD, pollEngine, test } from './fixtures';

const ins = (id: number) => (s: Awaited<ReturnType<typeof engine>>) => s.project.inserts.find(m => m.id === id)!;

test.describe('Mixer', () => {
  test('fader, mute and solo on a strip', async ({ app }) => {
    const strip = app.locator('.strip[data-ins="1"]');
    await expect(strip).toBeVisible();
    const vol0 = ins(1)(await engine(app)).vol;

    // drag the fader cap down: quieter, one undo step
    const cap = await centre(strip.locator('.fader .cap'));
    await drag(app, cap, { x: cap.x, y: cap.y + 50 });
    await pollEngine(app, s => ins(1)(s).vol).toBeLessThan(vol0);
    await app.keyboard.press(`${MOD}+z`);
    await pollEngine(app, s => ins(1)(s).vol).toBeCloseTo(vol0, 6);

    // the light (FL): lit = heard. Click = off / on; right-click = solo, which turns the others' lights off
    const led = strip.locator('.mixled');
    const other = app.locator('.strip[data-ins="2"] .mixled');
    await expect(led).toHaveClass(/\bon\b/);
    await led.click();
    await pollEngine(app, s => ins(1)(s).muted).toBe(true);
    await expect(led).not.toHaveClass(/\bon\b/);
    await led.click();
    await pollEngine(app, s => ins(1)(s).muted).toBe(false);
    await expect(led).toHaveClass(/\bon\b/);
    await led.click({ button: 'right' });
    await pollEngine(app, s => ins(1)(s).solo).toBe(true);
    await expect(led).toHaveClass(/\bsolo\b/);
    await expect(other).not.toHaveClass(/\bon\b/);
    // a dark light clicked while another track is soloed joins the solo (the click is heard)
    await other.click();
    await pollEngine(app, s => ins(2)(s).solo).toBe(true);
    await expect(other).toHaveClass(/\bon\b/);
    // Ctrl+click solos too: this one alone again; and again = no solo at all
    await led.click({ modifiers: [MOD === 'Meta' ? 'Meta' : 'Control'] });
    await pollEngine(app, s => [ins(1)(s).solo, ins(2)(s).solo]).toEqual([true, false]);
    await led.click({ modifiers: [MOD === 'Meta' ? 'Meta' : 'Control'] });
    await pollEngine(app, s => s.project.inserts.some(m => m.solo)).toBe(false);
    await expect(other).toHaveClass(/\bon\b/);
    // a middle click solos as well (and takes the solo off again)
    await led.click({ button: 'middle' });
    await pollEngine(app, s => [ins(1)(s).solo, ins(2)(s).solo]).toEqual([true, false]);
    await led.click({ button: 'middle' });
    await pollEngine(app, s => s.project.inserts.some(m => m.solo)).toBe(false);
  });

  test('Alt+← / → move the selected insert (FL), the strips slide, one undo step each', async ({ app }) => {
    const order = (s: Awaited<ReturnType<typeof engine>>) => s.project.inserts.map(m => m.id);
    const before = order(await engine(app));
    expect(before.length).toBeGreaterThan(3);
    const id = before[1];
    // a press in the Mixer gives it the keyboard: Alt+→ is its key now, not the next marker's
    await app.locator(`.strip[data-ins="${id}"] .nmrow`).click();
    await app.keyboard.press('Alt+ArrowRight');
    // the move animates (a short slide: checked at once, it lasts 140 ms), and settles back in place
    expect(await app.locator(`.strip[data-ins="${id}"]`).evaluate(el => el.getAnimations().some(a => a.id === 'insert-order'))).toBe(true);
    await pollEngine(app, order).toEqual([before[0], before[2], id, ...before.slice(3)]);
    // the strip shows its new number (its place), and the readout says where it went (not a marker jump)
    await expect(app.locator('.striprow > .strip[data-ins]').nth(2)).toHaveAttribute('data-ins', String(id));
    await expect(app.locator(`.strip[data-ins="${id}"] .num`)).toHaveText('2');
    await expect(app.locator('[data-readout]')).toContainText('insert 2 of');
    await expect.poll(() => app.locator(`.strip[data-ins="${id}"]`).evaluate(el => el.getAnimations().filter(a => a.id === 'insert-order').length)).toBe(0);
    await app.keyboard.press('Alt+ArrowLeft');
    await pollEngine(app, order).toEqual(before);
    // the first insert cannot go further left (the Master stays first)
    await app.keyboard.press('Alt+ArrowLeft');
    await expect(app.locator('[data-readout]')).toContainText('already the first insert');
    expect(order(await engine(app))).toEqual(before);
    // the strip menu does the same; undo takes one move back
    await app.locator(`.strip[data-ins="${id}"] .nmrow`).click({ button: 'right' });
    await expect(app.getByRole('menuitem', { name: 'Move left' })).toBeDisabled();
    await app.getByRole('menuitem', { name: 'Move right' }).click();
    await pollEngine(app, order).toEqual([before[0], before[2], id, ...before.slice(3)]);
    await app.keyboard.press(`${MOD}+z`);
    await pollEngine(app, order).toEqual(before);
  });

  test('Alt+→ moves an insert in the floating Mixer too', async ({ app }) => {
    await app.evaluate(async () => {
      const url = '/src/state/docking.ts';
      const docking = await import(/* @vite-ignore */ url);
      docking.floatPane('mix');
    });
    const win = app.locator('.mixwin');
    await expect(win).toBeVisible();
    const order = (s: Awaited<ReturnType<typeof engine>>) => s.project.inserts.map(m => m.id);
    const before = order(await engine(app)), id = before[1];
    await win.locator(`.strip[data-ins="${id}"] .nmrow`).click();
    await app.keyboard.press('Alt+ArrowRight');
    await pollEngine(app, order).toEqual([before[0], before[2], id, ...before.slice(3)]);
  });

  test('soloing a bus keeps its source light green', async ({ app }) => {
    await app.evaluate(async () => {
      const url = '/src/state/actions.ts';
      const actions = await import(/* @vite-ignore */ url);
      actions.setInsert(1, { sends: [{ to: 2, gain: 1 }] }, 'Route source to bus');
    });
    const source = app.locator('.strip[data-ins="1"] .mixled');
    const bus = app.locator('.strip[data-ins="2"] .mixled');
    await bus.click({ button: 'right' });
    await expect(bus).toHaveClass(/\bsolo\b/);
    await expect(source).toHaveClass(/\bon\b/);
    await expect(source).not.toHaveClass(/\bsolo\b/);
  });

  test('the track EQ: knobs, slope, light and undo, heard by the engine', async ({ app }) => {
    // the EQ's curve on the strips is a switch in the Mixer's menu (off until asked for)
    await app.locator('.mixhd').click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: 'EQ on tracks' }).click();
    await app.locator('.strip[data-ins="3"] .nmrow').click();
    const panel = app.locator('.eqpanel');
    // the docked mixer at its default height keeps the chain panel for the effects: the EQ is its header alone
    await expect(panel.locator('.eqhd')).toBeVisible();
    await expect(panel.locator('.eqgraph')).toHaveCount(0);
    // the Mix view has the room for the graph: it opens from its header (collapsed until then)
    await app.locator('.mixhd').dblclick({ position: { x: 700, y: 12 } });
    await expect(panel.locator('.eqgraph')).toHaveCount(0);
    await panel.locator('.eqhd .eqt').click();
    await expect(panel.locator('.eqgraph')).toBeVisible();
    // the graph's LO point dragged up and right: more low end, a higher corner, one undo step
    const low = panel.locator('.eqh[data-h="lo"]');
    const c = await centre(low);
    await drag(app, c, { x: c.x + 20, y: c.y - 30 });
    await pollEngine(app, s => ins(3)(s).eq?.lo ?? 0).toBeGreaterThan(3);
    expect(ins(3)(await engine(app)).eq?.loF).toBeGreaterThan(100);
    // HP dragged right switches the high-pass on
    const hp = await centre(panel.locator('.eqh[data-h="hp"]'));
    await drag(app, hp, { x: hp.x + 60, y: hp.y });
    await pollEngine(app, s => ins(3)(s).eq?.hp ?? 20).toBeGreaterThan(40);
    // the strip's curve shows it (no longer the flat line)
    await expect(app.locator('.strip[data-ins="3"] .seq .eqcurve')).not.toHaveClass(/\bflat\b/);
    await panel.getByRole('button', { name: '48', exact: true }).click();
    await pollEngine(app, s => ins(3)(s).eq?.slope).toBe('hard');
    await panel.locator('.eqhd .eqled').click();
    await pollEngine(app, s => ins(3)(s).eq?.on).toBe(false);
    // bypassed, the strip still draws the curve the EQ is set to (dashed), not a flat line
    const off = await app.locator('.strip[data-ins="3"] .seq .eqcurve.off .line').getAttribute('d');
    expect(new Set(off!.split('L').map(p => p.split(' ')[1])).size).toBeGreaterThan(3);
    for (let i = 0; i < 4; i++) await app.keyboard.press(`${MOD}+z`);
    await pollEngine(app, s => ins(3)(s).eq?.lo ?? 0).toBe(0);
    await expect(app.locator('.strip[data-ins="3"] .seq .eqcurve')).toHaveClass(/\bflat\b/);
  });

  test('track width from the Mixer title bar: compact hides the EQ, wide shows its knobs', async ({ app }) => {
    const strip = app.locator('.strip[data-ins="1"]');
    const w0 = (await strip.boundingBox())!.width;
    const bar = app.locator('.mixhd');
    // this test walks the strip rungs the cable lane would shed (#437): routing off, the docked
    // strips keep them — the Cables chip or Show → Cables in docked Mixer puts the lane back
    await bar.click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: 'Cables in docked Mixer' }).click();
    // the docked mixer at its default height: full knobs and the dB readout; the EQ comes with its switch
    await expect(strip.locator('.sctl.k-full')).toBeVisible();
    await expect(strip.locator('.db')).toBeVisible();
    await expect(strip.locator('.seq')).toHaveCount(0);
    await bar.click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: 'EQ on tracks' }).click();
    await expect(strip.locator('.seq')).toBeVisible();
    await expect(strip.locator('.seqk')).toHaveCount(0);
    await bar.click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: /Wide/ }).click();
    expect((await strip.boundingBox())!.width).toBeGreaterThan(w0 + 20);
    // still too short for the EQ's knobs: they wait for a taller mixer, the fader keeps its room
    await expect(strip.locator('.seq')).toBeVisible();
    await expect(strip.locator('.seqk')).toHaveCount(0);
    // the Mix view has the height: the knobs are there
    await bar.dblclick({ position: { x: 700, y: 12 } });
    const full = app.locator('.mixview .strip[data-ins="1"]');
    await expect(full.locator('.seqk .miniknob')).toHaveCount(5);
    await app.locator('.mixview .mixhd').dblclick({ position: { x: 700, y: 12 } });
    await bar.click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: /Compact/ }).click();
    await expect(strip.locator('.seq')).toHaveCount(0);
    expect((await strip.boundingBox())!.width).toBeLessThan(w0 - 10);
  });

  test('what the strips show: effects only in the rack, no values, no dB readout; the meters keep one frame', async ({ app }) => {
    const strip = app.locator('.strip[data-ins="1"]');
    const bar = app.locator('.mixhd');
    const sw = async (name: string) => { await bar.click({ button: 'right', position: { x: 700, y: 12 } }); await app.getByRole('menuitemcheckbox', { name }).click(); };
    // the rungs asserted below are the cable-free ones: the docked lane (#437) would shed them
    await sw('Cables in docked Mixer');
    // left and right in one frame, the same width on every strip, on whole pixels
    const frames = await app.locator('.strip[data-ins] .meters').evaluateAll(els => els.map(e => { const r = e.getBoundingClientRect(); return [r.left % 1, r.width]; }));
    expect(new Set(frames.map(f => f.join(':'))).size).toBe(1);
    expect(frames[0][0]).toBe(0);
    await expect(strip.locator('.meters .meter')).toHaveCount(2);
    // the level's scale: on the master, and on the strip under the pointer
    await expect(app.locator('.strip[data-ins="0"] .mscale')).toBeVisible();
    await expect(app.locator('.strip[data-ins="2"] .mscale')).toBeHidden();
    await strip.locator('.fwrap').hover();
    await expect(strip.locator('.mscale')).toBeVisible();
    // maximized, the strips list their effects; switched off, the fader and meters take that room
    await bar.dblclick({ position: { x: 700, y: 12 } });
    const full = app.locator('.mixview .strip[data-ins="1"]');
    await expect(full.locator('.sfx')).toBeVisible();
    const h0 = (await full.locator('.fwrap').boundingBox())!.height;
    await app.locator('.mixview .mixhd').click({ button: 'right', position: { x: 700, y: 12 } });
    await app.getByRole('menuitemcheckbox', { name: 'Effects on tracks' }).click();
    await expect(full.locator('.sfx')).toHaveCount(0);
    expect((await full.locator('.fwrap').boundingBox())!.height).toBeGreaterThan(h0 + 100);
    // the Mix view keeps its cables and send dots while the docked switch is off
    await expect(app.locator('.mixview .routelane')).toBeVisible();
    await expect(full.locator('.rtport')).toHaveCount(1);
    await app.locator('.mixview .mixhd').dblclick({ position: { x: 700, y: 12 } });
    // docked: the values under the knobs and the dB readout
    await expect(strip.locator('.pantxt').first()).toBeAttached();
    await sw('Pan and stereo values');
    await expect(strip.locator('.pantxt').first()).toBeHidden();
    await sw('Volume in dB');
    await expect(strip.locator('.db')).toHaveCount(0);
    // a strip's own menu offers the same switches, and they survive a reload
    await strip.locator('.nmrow').click({ button: 'right' });
    await app.locator('.menu.ctxmenu').getByText('Mixer layout').hover();
    await expect(app.getByRole('menuitemcheckbox', { name: 'Volume in dB' })).toHaveAttribute('aria-checked', 'false');
    await app.keyboard.press('Escape');
    await app.reload();
    await expect(app.locator('.strip[data-ins="1"] .fader')).toBeVisible();
    await expect(app.locator('.strip[data-ins="1"] .db')).toHaveCount(0);
  });

  test('add an effect from the picker, open its window, close it', async ({ app }) => {
    // select insert 1: the side panel shows its chain
    await app.locator('.strip[data-ins="1"] .nmrow').click();
    const n0 = ins(1)(await engine(app)).fx.length;
    await app.getByText('Add effect', { exact: true }).click();
    const search = app.getByPlaceholder('Search effects, presets and plugins');
    await expect(search).toBeFocused();
    await search.fill('delay');
    await search.press('Enter');
    await pollEngine(app, s => ins(1)(s).fx.length).toBe(n0 + 1);
    const added = ins(1)(await engine(app)).fx[n0];
    expect(added.type).toBe('delay');
    await expect(search).toBeHidden();

    // a new effect opens its window; closing it and clicking its row in the chain reopens it
    const win = app.locator(`[data-fxwin="${added.id}"]`);
    const close = win.locator('.winhd .closebtn');
    await expect(win).toBeVisible();
    await close.click();
    await expect(win).toBeHidden();
    await app.locator('.slot').filter({ hasText: /delay/i }).last().click();
    await expect(win).toBeVisible();
    await close.click();
    await expect(win).toBeHidden();

    // removing it from the chain is one undo step
    await app.locator('.slot').filter({ hasText: /delay/i }).last().getByRole('button', { name: '×' }).click();
    await pollEngine(app, s => ins(1)(s).fx.length).toBe(n0);
    await app.keyboard.press(`${MOD}+z`);
    await pollEngine(app, s => ins(1)(s).fx.some(f => f.id === added.id)).toBe(true);
  });

  test('the parameter slider of a hosted plugin follows a whole drag', async ({ app }) => {
    await app.locator('.strip[data-ins="1"] .nmrow').click();
    const n0 = ins(1)(await engine(app)).fx.length;
    await app.getByText('Add effect', { exact: true }).click();
    const search = app.getByPlaceholder('Search effects, presets and plugins');
    await search.fill('Decapitator');
    await search.press('Enter');
    await pollEngine(app, s => ins(1)(s).fx.length).toBe(n0 + 1);
    const added = ins(1)(await engine(app)).fx[n0];
    expect(added.type).toBe('plugin');

    // a plugin shows its own window (the rack row opens it); the gear in that window's header flips
    // it to Synkopa's settings view — a panel docked under the header — with the parameter list
    await app.locator(`.slot[data-motion-fx="${added.id}"]`).click();
    await expect.poll(() => app.evaluate(async id =>
      (window as unknown as { __waveMock: { pluginEditorOpen(id: number): Promise<boolean> } }).__waveMock.pluginEditorOpen(id), added.id)).toBe(true);
    await app.evaluate(id => (window as unknown as { __waveMock: { pressEditorSettings(id: number): void } }).__waveMock.pressEditorSettings(id), added.id);
    const tab = app.locator(`[data-plugtab="${added.id}"]`);
    const slider = tab.getByRole('slider', { name: 'Drive' });
    await expect(slider).toBeVisible();
    const box = (await slider.boundingBox())!;
    const y = box.y + box.height / 2;
    // press on the left end, drag to the right end in many steps: the value must keep following
    await app.mouse.move(box.x + 4, y);
    await app.mouse.down();
    await app.mouse.move(box.x + box.width * 0.5, y, { steps: 6 });
    await expect.poll(async () => +(await slider.inputValue())).toBeGreaterThan(0.4);
    await app.mouse.move(box.x + box.width - 4, y, { steps: 6 });
    await app.mouse.up();
    await expect.poll(async () => +(await slider.inputValue())).toBeGreaterThan(0.9);
    // the plugin itself got the last value
    await expect.poll(() => app.evaluate(async id => {
      const be = (window as unknown as { __waveMock: { pluginParams(id: number): Promise<{ name: string; value: number }[]> } }).__waveMock;
      return (await be.pluginParams(id)).find(p => p.name === 'Drive')!.value;
    }, added.id)).toBeGreaterThan(0.9);
    // the play icon flips the window back to the plugin view: the settings panel goes
    await app.evaluate(id => (window as unknown as { __waveMock: { pressEditorView(id: number): void } }).__waveMock.pressEditorView(id), added.id);
    await expect(tab).toBeHidden();
  });

  test('an undocked plugin window flips to a settings window of its own under its header', async ({ app }) => {
    await app.locator('.strip[data-ins="1"] .nmrow').click();
    const n0 = ins(1)(await engine(app)).fx.length;
    await app.getByText('Add effect', { exact: true }).click();
    const search = app.getByPlaceholder('Search effects, presets and plugins');
    await search.fill('Decapitator');
    await search.press('Enter');
    await pollEngine(app, s => ins(1)(s).fx.length).toBe(n0 + 1);
    const added = ins(1)(await engine(app)).fx[n0];

    // the plugin's own window is open and undocked: its settings view cannot live in the app's window
    await app.locator(`.slot[data-motion-fx="${added.id}"]`).click();
    await expect.poll(() => app.evaluate(async id =>
      (window as unknown as { __waveMock: { pluginEditorOpen(id: number): Promise<boolean> } }).__waveMock.pluginEditorOpen(id), added.id)).toBe(true);
    await app.evaluate(id => (window as unknown as { __waveMock: { pressEditorDock(id: number): void } }).__waveMock.pressEditorDock(id), added.id);

    // the gear flips it: a bare OS window under its header with the same settings view
    const popupP = app.waitForEvent('popup');
    await app.evaluate(id => (window as unknown as { __waveMock: { pressEditorSettings(id: number): void } }).__waveMock.pressEditorSettings(id), added.id);
    const popup = await popupP;
    const slider = popup.locator('.plugtab').getByRole('slider', { name: 'Drive' });
    await expect(slider).toBeVisible();
    // and the panel edits the plugin like the docked one does
    const box = (await slider.boundingBox())!;
    await popup.mouse.move(box.x + 4, box.y + box.height / 2);
    await popup.mouse.down();
    await popup.mouse.move(box.x + box.width - 4, box.y + box.height / 2, { steps: 6 });
    await popup.mouse.up();
    await expect.poll(async () => +(await slider.inputValue())).toBeGreaterThan(0.9);
    await expect.poll(() => app.evaluate(async id => {
      const be = (window as unknown as { __waveMock: { pluginParams(id: number): Promise<{ name: string; value: number }[]> } }).__waveMock;
      return (await be.pluginParams(id)).find(p => p.name === 'Drive')!.value;
    }, added.id)).toBeGreaterThan(0.9);
    // the play icon flips back: the settings-view window closes
    await app.evaluate(id => (window as unknown as { __waveMock: { pressEditorView(id: number): void } }).__waveMock.pressEditorView(id), added.id);
    await expect.poll(() => popup.isClosed()).toBe(true);
  });
});

test('resizing the docked Mixer keeps channel strips mounted as the cable lane appears and disappears', async ({ app }) => {
  const panel = app.locator('.mixer.docked');
  const strips = panel.locator('.strips');
  const channel = strips.locator('.strip[data-ins="1"]');
  await expect(channel).toBeVisible();
  const original = await channel.elementHandle();
  const splitter = app.locator('.docksplit').last();
  const resizeTo = async (height: number) => {
    const start = await centre(splitter);
    const delta = height - await strips.evaluate(el => el.clientHeight);
    await drag(app, start, { x: start.x, y: start.y - delta }, { steps: 12 });
  };
  await resizeTo(400);
  await expect(panel.locator('.routelane')).toBeVisible();
  await resizeTo(220);
  await expect(panel.locator('.routelane')).toHaveCount(0);
  expect(await original!.evaluate(el => el.isConnected)).toBe(true);
  await resizeTo(400);
  await expect(panel.locator('.routelane')).toBeVisible();
  expect(await original!.evaluate(el => el.isConnected)).toBe(true);
});
