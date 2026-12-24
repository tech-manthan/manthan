// The frames of the admin sections: page head plus the section's tabs (Models, People) or side
// navigation (Settings), so every page of a section looks and navigates the same.
import { useId, type ReactNode } from 'react';
import { MODELS_TABS, PEOPLE_TABS, SETTINGS_SIDE } from '../sections';
import { PageHead, RouteTabs, SideNav } from './PageHead';

interface FrameProps {
  sub?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}

export function ModelsFrame({ sub, actions, children }: FrameProps) {
  return (
    <>
      <PageHead title="Models" sub={sub} actions={actions} />
      <RouteTabs label="Models" tabs={MODELS_TABS} />
      {children}
    </>
  );
}

export function PeopleFrame({ actions, children }: Omit<FrameProps, 'sub'>) {
  return (
    <>
      <PageHead title="People" sub="Everyone who can use this server" actions={actions} />
      <RouteTabs label="People" tabs={PEOPLE_TABS} />
      {children}
    </>
  );
}

export function SettingsFrame({ children }: { children: ReactNode }) {
  return (
    <>
      <PageHead title="Settings" sub="Every setting can also be set in the config file. Changes here take effect straight away." />
      <div className="cols">
        <SideNav label="Settings sections" items={SETTINGS_SIDE} />
        <div className="main-col">{children}</div>
      </div>
    </>
  );
}

/** A titled section card. */
export function Sec({ title, sub, aside, children, id }: { title: ReactNode; sub?: ReactNode; aside?: ReactNode; children: ReactNode; id?: string }) {
  const auto = useId().replace(/:/g, '');
  const hid = `${id ?? auto}-h`;
  return (
    <section className="card sec" aria-labelledby={hid} id={id}>
      <div className="sec-head">
        <h2 id={hid}>{title}</h2>
        {aside ? <div className="sec-aside">{aside}</div> : null}
        {sub ? <p>{sub}</p> : null}
      </div>
      {children}
    </section>
  );
}
