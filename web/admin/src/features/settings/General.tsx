// /admin/settings: General. The server's name (from the theme), the address in use, maintenance
// mode, prompt logging and how long records are kept, each a runtime flag.
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import { qk } from '../../lib/query';
import { useTheme } from '../../lib/theme/provider';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { runningFor } from '../overview/summary';
import { FlagSetting } from './FlagSetting';

export function General() {
  const { theme } = useTheme();
  const stats = useQuery({ queryKey: qk.stats, queryFn: () => ep.stats() });
  return (
    <SettingsFrame>
      <Sec title="General">
        <dl className="facts">
          <dt>Server name</dt>
          <dd>
            {theme.productName}{' '}
            <Link to="/admin/settings/appearance" className="link quiet">
              Change in Appearance
            </Link>
          </dd>
          <dt>Address</dt>
          <dd>
            <span className="mono">{window.location.origin}</span>
            <span className="lbl block">Links in emails use public_url from the config file, so they always match how people reach the server.</span>
          </dd>
          {stats.data ? (
            <>
              <dt>Version</dt>
              <dd className="mono">
                {stats.data.version} · {runningFor(stats.data.uptime_s)}
              </dd>
            </>
          ) : null}
        </dl>
      </Sec>
      <Sec title="Maintenance" sub="While it is on, models, sign-up and sign-in answer “down for maintenance”. Admin pages keep working.">
        <FlagSetting flagKey="ops.maintenance.enabled" label="Maintenance mode" />
        <FlagSetting flagKey="ops.maintenance.message" label="Message people see" />
      </Sec>
      <Sec title="Privacy and records">
        <FlagSetting
          flagKey="privacy.log_prompts"
          label="Keep a record of prompts and answers"
          hint="Off: only counts and timings are kept. On: what was sent is written to the server log, and each person can see that it is on."
        />
        <FlagSetting flagKey="privacy.usage_retention_days" label="Keep request records for, days" hint="Older records are deleted each night." />
        <FlagSetting flagKey="privacy.audit_retention_days" label="Keep the audit log for, days" hint="At least 30." />
      </Sec>
    </SettingsFrame>
  );
}
