import { api, errText, useLoad } from './api';
import { confirmDialog } from './dialogs';
import { Msg, useNote } from './ui';

interface DeviceSession {
  id: number;
  created: string;
  last_seen: string | null;
  ip: string | null;
  user_agent: string | null;
  current: boolean;
}

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : 'unknown';
}

export function SessionsCard() {
  const { data, error, reload } = useLoad(() => api<{ sessions: DeviceSession[] }>('GET', '/account/sessions'), []);
  const [note, out] = useNote();
  const rows = data?.sessions ?? [];
  const revoke = async (s: DeviceSession) => {
    try {
      await api('DELETE', `/account/sessions/${s.id}`);
      reload();
    } catch (e) {
      out(errText(e), true);
    }
  };
  const revokeOthers = async () => {
    const ok = await confirmDialog({
      title: 'Sign out everywhere else',
      body: 'Every other signed in device will need to sign in again.',
      keep: 'Keep them',
      confirm: 'Sign out',
      danger: true,
    });
    if (!ok) return;
    try {
      await api('POST', '/account/sessions/revoke-others', {});
      reload();
    } catch (e) {
      out(errText(e), true);
    }
  };
  return (
    <div class="card device-list">
      {error ? <Msg text={error} bad /> : null}
      {rows.map(s => (
        <div class="device-row" key={s.id}>
          <div class="device-info">
            <b>{s.user_agent || 'Unknown device'}</b>
            {s.current ? <span class="ok-msg">This device</span> : null}
            <span class="muted">{`${s.ip || 'unknown address'}, last active ${when(s.last_seen)}, signed in ${when(s.created)}`}</span>
          </div>
          {s.current ? null : <button onClick={() => revoke(s)}>Revoke</button>}
        </div>
      ))}
      <div class="row">
        <button disabled={rows.length < 2} onClick={revokeOthers}>
          Sign out everywhere else
        </button>
      </div>
      {note}
    </div>
  );
}
