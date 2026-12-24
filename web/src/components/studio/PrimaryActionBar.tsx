import { Copy } from '../Inspector';
import { U1Activity } from '../U1Activity';

/** A value for Snapmaker Orca, and the words on the button that copies it. */
export type CopyValue = { label: string; copy: string };

/** Every state the studio can be in, as far as its buttons care. */
export type Actions =
  /** The answer is still on its way, so there is nothing to press yet. */
  | { kind: 'waiting' }
  | {
      kind: 'example';
      /** A setting just changed and the file is being made again. */
      busy?: boolean;
      download?: () => void;
      /** Overhang is hanging in the air, and this holds it up. */
      support?: { label: string; act: () => void };
      /** One plate cannot hold these filaments, so splitting comes before saving. */
      split?: Press;
      /** The split plates are in view, with their own buttons. */
      led?: boolean;
      /** Something else worth doing with this example. */
      also?: Press;
      /** Puts the fixed copy on the plate. Going back is a button over the plate itself. */
      showFix?: () => void;
      /** The fixed copy is still being made. */
      preparing?: boolean;
      /** The fixed copy is on the plate now. */
      fixing?: boolean;
      /** What to type into Orca, which is the real way out of the problem. */
      setting?: CopyValue;
    }
  | {
      kind: 'model';
      busy: boolean;
      blocked: boolean;
      save: () => void;
      /** Optional local Snapmaker Orca bridge handoff (shown only when local bridge is active). */
      openOrca?: () => void;
      /** Optional headless Slice & Verify via Snapmaker Orca (shown when paired & active). */
      sliceVerify?: () => void;
      /** Overhang is hanging in the air, so holding it up comes before saving. */
      support?: { label: string; act: () => void };
      /** One plate cannot hold these filaments, so splitting comes before saving. */
      split?: Press;
      /** The split plates are in view, with their own buttons. */
      led?: boolean;
    }
  | {
      kind: 'fail';
      /** `none` means the file cannot be fixed here, so only Orca can. */
      copy: 'available' | 'working' | 'failed' | 'ready' | 'none';
      /** The kind of file the fixed copy is saved as. */
      ending: string;
      /** The fixed plate is going back into its archive. */
      packing: boolean;
      saved: boolean;
      download: () => void;
      again: () => void;
      /** Goes to the steps for Snapmaker Orca, further down the page. */
      steps: () => void;
    }
  /** The one next step after a check. It is quiet once it has led to a section with its own button. */
  | {
      kind: 'next';
      main?: Press;
      quiet?: boolean;
      second?: Press;
      /** Something is being made and checked, and this says what. */
      busy?: string;
    }
  | { kind: 'reload' }
  /** The browser has no room for this file. The command line has. */
  | { kind: 'large'; command: string }
  | { kind: 'foreign'; convert?: () => void }
  | { kind: 'unreadable'; again?: () => void; reset?: () => void };

export type Press = { label: string; act: () => void; disabled?: boolean };

/** The one main action for this state, and the quiet ones beside it. */
export function choose(
  a: Actions,
  open: () => void,
): { main?: Press | CopyValue; quiet?: boolean; second?: Press; extra?: Press } {
  const pick = (label: string): Press => ({ label, act: open });
  switch (a.kind) {
    case 'waiting':
      return {};
    case 'example': {
      const own = pick('Open my file');
      // Opening a file of your own stays in the list of files, so this keeps to two.
      if (a.split)
        return {
          main: { ...a.split, disabled: a.busy },
          second: a.download && !a.busy ? { label: 'Save as one plate', act: a.download } : undefined,
          quiet: a.led,
        };
      const payoff: Press | CopyValue | undefined = a.support
        ? { ...a.support, disabled: a.busy }
        : a.showFix && !a.fixing
          ? { label: 'Show the fix', act: a.showFix, disabled: a.preparing }
          : (a.setting ??
            (a.download && {
              label: 'Save for Orca',
              act: a.download,
              disabled: a.busy,
            }));
      return payoff ? { main: payoff, second: own } : { main: own, second: a.also };
    }
    case 'model':
      if (a.split && !a.blocked)
        return {
          main: { ...a.split, disabled: a.busy },
          second: a.busy ? undefined : { label: 'Save as one plate', act: a.save },
          extra: a.busy || !a.openOrca ? undefined : { label: 'Open in Orca', act: a.openOrca },
          quiet: a.led,
        };
      if (a.support)
        return {
          main: { ...a.support, disabled: a.busy },
          second: a.busy || a.blocked ? undefined : { label: 'Save without supports', act: a.save },
        };
      if (a.sliceVerify && a.openOrca)
        return {
          main: {
            label: a.busy ? 'Updating' : 'Slice and check',
            act: a.sliceVerify,
            disabled: a.busy || a.blocked,
          },
          second: a.busy || a.blocked ? undefined : { label: 'Open in Orca', act: a.openOrca },
          extra: a.busy || a.blocked ? undefined : { label: 'Save for Orca', act: a.save },
        };
      if (a.openOrca)
        return {
          main: {
            label: a.busy ? 'Updating' : 'Open in Orca',
            act: a.openOrca,
            disabled: a.busy || a.blocked,
          },
          second: a.busy || a.blocked ? undefined : { label: 'Save for Orca', act: a.save },
        };
      return {
        main: {
          label: a.busy ? 'Updating' : 'Save for Orca',
          act: a.save,
          disabled: a.busy || a.blocked,
        },
      };
    case 'fail':
      if (a.copy === 'available')
        return {
          main: { label: 'Try a fix', act: a.again },
          second: pick('Open re-sliced file'),
        };
      // The steps for the saved file are on the page now, so nothing here competes with them.
      if (a.saved) return { main: { label: 'Save again', act: a.download }, quiet: true };
      // No button until the copy is done, so none changes its job under the pointer.
      if (a.copy === 'working') return {};
      if (a.copy === 'ready')
        return {
          main: {
            label: a.packing ? 'Packing the fixed copy' : 'Save fixed file',
            act: a.download,
            disabled: a.packing,
          },
          second: pick('Open re-sliced file'),
        };
      return {
        main: { label: 'See how to fix it', act: a.steps },
        second: a.copy === 'failed' ? { label: 'Try again', act: a.again } : pick('Open re-sliced file'),
      };
    case 'next':
      return { main: a.main ?? pick('Open re-sliced file'), quiet: a.quiet, second: a.second };
    case 'reload':
      return { main: { label: 'Reload Drawplate', act: () => window.location.reload() } };
    case 'large':
      return {
        main: { label: 'Copy the command', copy: a.command },
        second: pick('Open another file'),
      };
    case 'foreign':
      return a.convert
        ? {
            main: { label: 'Convert for U1', act: a.convert },
            second: pick('Open another file'),
          }
        : { main: pick('Open another file') };
    case 'unreadable':
      if (a.reset) return {
        main: { label: 'Use file settings', act: a.reset },
        second: pick('Open another file'),
      };
      return {
        main: pick('Open another file'),
        second: a.again && { label: 'Try again', act: a.again },
      };
  }
}

export function PrimaryActionBar({ actions, open }: { actions: Actions; open: () => void }) {
  if (actions.kind === 'fail' && actions.packing)
    return <U1Activity compact label="Packing the fixed copy" />;
  if ((actions.kind === 'fail' && actions.copy === 'working') ||
      (actions.kind === 'example' && actions.preparing))
    return <U1Activity compact label="Checking the fixed copy" />;
  if (actions.kind === 'next' && actions.busy) return <U1Activity compact label={actions.busy} />;
  const { main, quiet, second, extra } = choose(actions, open);
  if (!main) return <div className="ghost action-ghost" />;
  const look = 'btn btn-large ' + (quiet ? 'btn-raised' : 'btn-primary');
  return (
    <div className="action-bar">
      {'copy' in main ? (
        <Copy key={main.copy} value={main.copy} label={main.label} className={look} />
      ) : (
        <button type="button" className={look} disabled={main.disabled} onClick={main.act}>
          {main.label}
        </button>
      )}
      {second && (
        <button type="button" className="btn btn-raised btn-large" onClick={second.act}>
          {second.label}
        </button>
      )}
      {extra && (
        <button type="button" className="btn btn-large" onClick={extra.act}>
          {extra.label}
        </button>
      )}
    </div>
  );
}
