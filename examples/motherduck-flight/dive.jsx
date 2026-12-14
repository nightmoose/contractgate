import { useSQLQuery, useRunFlight, useFlightRun } from '@motherduck/react-sql-query';
import {
	Bar,
	BarChart,
	CartesianGrid,
	ResponsiveContainer,
	Tooltip,
	XAxis,
	YAxis,
} from 'recharts';
import { AlertTriangle, RefreshCw } from 'lucide-react';

// Substituted by deploy.py when this Dive is published, from the Flight's
// id and its configured DCG_DATABASE (default "my_db").
const FLIGHT_ID = '__FLIGHT_ID__';
const DATABASE = '__DATABASE__';
const SCHEMA = 'dcg_showcase';
const T = (table) => `"${DATABASE}"."${SCHEMA}".${table}`;

export const REQUIRED_DATABASES = [
	{
		type: 'database',
		path: `md:${DATABASE}`,
		alias: DATABASE,
	},
];

const N = (value) => (value == null ? 0 : Number(value));

const COLORS = {
	primary: '#0777b3',
	positive: '#2d7a00',
	negative: '#bc1200',
	muted: '#6a6a6a',
	text: '#231f20',
	bg: '#f8f8f8',
};

function Kpi({ label, value, isPending }) {
	return (
		<div>
			{isPending ? (
				<div className="h-12 w-20 animate-pulse rounded" style={{ background: '#e5e5e5' }} />
			) : (
				<p className="text-5xl font-bold" style={{ color: COLORS.text }}>
					{value.toLocaleString()}
				</p>
			)}
			<p className="text-sm mt-2" style={{ color: COLORS.muted }}>
				{label}
			</p>
		</div>
	);
}

function StatusBadge({ status }) {
	const styles = {
		open: { color: COLORS.negative, label: 'open' },
		still_failing: { color: COLORS.negative, label: 'still failing' },
		replayed: { color: COLORS.positive, label: 'replayed' },
	};
	const style = styles[status] || { color: COLORS.muted, label: status };
	return (
		<span className="text-sm font-medium" style={{ color: style.color }}>
			{style.label}
		</span>
	);
}

export default function DataContractGateQuarantineBoard() {
	const kpis = useSQLQuery(`
    SELECT
      (SELECT COALESCE(SUM(checked), 0) FROM ${T('gate_runs')}) AS checked,
      (SELECT COUNT(*) FROM ${T('charges')}) AS loaded,
      (SELECT COUNT(*) FROM ${T('charges_quarantine')} WHERE status = 'open') AS quarantined_open,
      (SELECT COUNT(*) FROM ${T('charges_quarantine')} WHERE status = 'replayed') AS replayed
  `);

	const violationsByRule = useSQLQuery(`
    SELECT
      first_violation_field AS field,
      first_violation_kind AS kind,
      COUNT(*) AS n
    FROM ${T('charges_quarantine')}
    GROUP BY 1, 2
    ORDER BY n DESC
    LIMIT 10
  `);

	const quarantineRows = useSQLQuery(`
    SELECT
      event_id,
      status,
      first_violation_field,
      first_violation_kind,
      first_violation_message,
      strftime(quarantined_at, '%Y-%m-%d %H:%M') AS quarantined_at
    FROM ${T('charges_quarantine')}
    ORDER BY quarantined_at DESC
    LIMIT 20
  `);

	const runs = useSQLQuery(`
    SELECT
      mode,
      strftime(started_at, '%Y-%m-%d %H:%M') AS started_at,
      checked,
      passed,
      quarantined,
      replayed
    FROM ${T('gate_runs')}
    ORDER BY started_at DESC
    LIMIT 8
  `);

	const refetchAll = () => {
		kpis.refetch();
		violationsByRule.refetch();
		quarantineRows.refetch();
		runs.refetch();
	};

	const loadRun = useRunFlight(FLIGHT_ID);
	const loadStatus = useFlightRun(FLIGHT_ID, loadRun.data?.runNumber, {
		onFinished: (run) => {
			if (run.status === 'SUCCEEDED') refetchAll();
		},
	});
	const loadBusy = loadRun.isPending || loadStatus.isChecking;

	const replayRun = useRunFlight(FLIGHT_ID);
	const replayStatus = useFlightRun(FLIGHT_ID, replayRun.data?.runNumber, {
		onFinished: (run) => {
			if (run.status === 'SUCCEEDED') refetchAll();
		},
	});
	const replayBusy = replayRun.isPending || replayStatus.isChecking;

	const kpiRow = Array.isArray(kpis.data) ? kpis.data[0] : undefined;

	const violationBars = (Array.isArray(violationsByRule.data) ? violationsByRule.data : []).map(
		(row) => ({
			rule: `${row.field}: ${row.kind}`,
			count: N(row.n),
		}),
	);

	const quarantineList = Array.isArray(quarantineRows.data) ? quarantineRows.data : [];
	const runList = Array.isArray(runs.data) ? runs.data : [];

	return (
		<div className="p-6" style={{ background: COLORS.bg, minHeight: '100%' }}>
			<h1 className="text-2xl font-semibold" style={{ color: COLORS.text }}>
				DataContractGate quarantine board
			</h1>
			<p className="text-sm mb-6" style={{ color: COLORS.muted }}>
				Stripe-style charge events loaded through DataContractGate. Bad rows are quarantined
				with the field, rule, and message that failed.
			</p>

			<div className="grid grid-cols-4 gap-8 mb-8">
				<Kpi label="Checked" value={N(kpiRow?.checked)} isPending={kpis.isPending} />
				<Kpi label="Loaded" value={N(kpiRow?.loaded)} isPending={kpis.isPending} />
				<Kpi
					label="Quarantined (open)"
					value={N(kpiRow?.quarantined_open)}
					isPending={kpis.isPending}
				/>
				<Kpi label="Replayed" value={N(kpiRow?.replayed)} isPending={kpis.isPending} />
			</div>

			<div className="mb-4" style={{ display: 'flex', gap: '12px' }}>
				<button
					className="text-sm font-medium"
					disabled={loadBusy}
					onClick={() => loadRun.run({ DCG_MODE: 'load' })}
					style={{
						border: `1px solid ${COLORS.primary}`,
						color: loadBusy ? COLORS.muted : COLORS.primary,
						borderRadius: '6px',
						padding: '8px 14px',
						background: 'white',
					}}
				>
					<RefreshCw size={14} style={{ display: 'inline', marginRight: '6px' }} />
					{loadBusy ? 'Running…' : 'Run contract-gated load'}
				</button>
				<button
					className="text-sm font-medium"
					disabled={replayBusy}
					onClick={() => replayRun.run({ DCG_MODE: 'replay' })}
					style={{
						border: `1px solid ${COLORS.primary}`,
						color: replayBusy ? COLORS.muted : COLORS.primary,
						borderRadius: '6px',
						padding: '8px 14px',
						background: 'white',
					}}
				>
					{replayBusy ? 'Running…' : 'Replay with producer fix'}
				</button>
			</div>
			<div className="mb-6 text-sm" style={{ color: COLORS.muted }}>
				{loadRun.error && <p>Could not start the load: {loadRun.error.message}</p>}
				{loadStatus.error && <p>Could not check the load: {loadStatus.error.message}</p>}
				{loadStatus.status && <p>Load: {loadStatus.status}</p>}
				{replayRun.error && <p>Could not start the replay: {replayRun.error.message}</p>}
				{replayStatus.error && <p>Could not check the replay: {replayStatus.error.message}</p>}
				{replayStatus.status && <p>Replay: {replayStatus.status}</p>}
			</div>

			<h2 className="text-lg font-semibold mb-2" style={{ color: COLORS.text }}>
				Violations by field and rule
			</h2>
			{violationsByRule.isPending ? (
				<div className="animate-pulse rounded mb-8" style={{ height: 220, background: '#eee' }} />
			) : violationsByRule.isError ? (
				<p role="alert" className="mb-8">
					{String(violationsByRule.error)}
				</p>
			) : violationBars.length === 0 ? (
				<p className="text-sm mb-8" style={{ color: COLORS.muted }}>
					No quarantined rows yet. Run the contract-gated load.
				</p>
			) : (
				<ResponsiveContainer width="100%" height={220} className="mb-8">
					<BarChart data={violationBars} layout="vertical" margin={{ left: 24 }}>
						<CartesianGrid strokeDasharray="3 3" stroke="#eee" />
						<XAxis type="number" fontSize={11} allowDecimals={false} />
						<YAxis type="category" dataKey="rule" fontSize={11} width={160} />
						<Tooltip />
						<Bar dataKey="count" fill={COLORS.primary} />
					</BarChart>
				</ResponsiveContainer>
			)}

			<h2 className="text-lg font-semibold mb-2" style={{ color: COLORS.text }}>
				Quarantined rows
			</h2>
			{quarantineRows.isPending ? (
				<div className="animate-pulse rounded mb-8" style={{ height: 160, background: '#eee' }} />
			) : quarantineRows.isError ? (
				<p role="alert" className="mb-8">
					{String(quarantineRows.error)}
				</p>
			) : quarantineList.length === 0 ? (
				<p className="text-sm mb-8" style={{ color: COLORS.muted }}>
					Nothing quarantined.
				</p>
			) : (
				<table className="w-full text-sm mb-8" style={{ borderCollapse: 'collapse' }}>
					<thead>
						<tr style={{ textAlign: 'left', color: COLORS.muted }}>
							<th className="pb-2">Event id</th>
							<th className="pb-2">Status</th>
							<th className="pb-2">Field</th>
							<th className="pb-2">Rule</th>
							<th className="pb-2">Why</th>
						</tr>
					</thead>
					<tbody>
						{quarantineList.map((row) => (
							<tr key={row.event_id} style={{ borderTop: '1px solid #e5e5e5' }}>
								<td className="py-2" style={{ color: COLORS.text }}>
									{String(row.event_id)}
								</td>
								<td className="py-2">
									<StatusBadge status={String(row.status)} />
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{String(row.first_violation_field)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{String(row.first_violation_kind)}
								</td>
								<td className="py-2" style={{ color: COLORS.muted }}>
									{String(row.first_violation_message)}
								</td>
							</tr>
						))}
					</tbody>
				</table>
			)}

			<h2 className="text-lg font-semibold mb-2" style={{ color: COLORS.text }}>
				Recent gate runs
			</h2>
			{runs.isPending ? (
				<div className="animate-pulse rounded" style={{ height: 120, background: '#eee' }} />
			) : runs.isError ? (
				<p role="alert">{String(runs.error)}</p>
			) : runList.length === 0 ? (
				<p className="text-sm" style={{ color: COLORS.muted }}>
					<AlertTriangle size={14} style={{ display: 'inline', marginRight: '6px' }} />
					No runs yet.
				</p>
			) : (
				<table className="w-full text-sm" style={{ borderCollapse: 'collapse' }}>
					<thead>
						<tr style={{ textAlign: 'left', color: COLORS.muted }}>
							<th className="pb-2">Started</th>
							<th className="pb-2">Mode</th>
							<th className="pb-2">Checked</th>
							<th className="pb-2">Passed</th>
							<th className="pb-2">Quarantined</th>
							<th className="pb-2">Replayed</th>
						</tr>
					</thead>
					<tbody>
						{runList.map((row, index) => (
							<tr key={index} style={{ borderTop: '1px solid #e5e5e5' }}>
								<td className="py-2" style={{ color: COLORS.text }}>
									{String(row.started_at)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{String(row.mode)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{N(row.checked)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{N(row.passed)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{N(row.quarantined)}
								</td>
								<td className="py-2" style={{ color: COLORS.text }}>
									{N(row.replayed)}
								</td>
							</tr>
						))}
					</tbody>
				</table>
			)}
		</div>
	);
}
