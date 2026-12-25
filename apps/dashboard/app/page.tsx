import Image from "next/image";
import Link from "next/link";
import { createClient } from "@/lib/supabase/server";
import { signOut } from "./actions";
import {
  Activity,
  ArrowDownRight,
  ArrowUpRight,
  ArrowUpRightFromSquare,
  CircleHelp,
  Clock3,
  Command,
  GitBranch,
  Globe2,
  Plus,
  RadioTower,
  Search,
  Settings2,
  ShieldCheck,
  Webhook,
  type LucideIcon,
} from "lucide-react";

const deliveries = [
  { id: "dlv_8f2a91", event: "invoice.payment_succeeded", endpoint: "Billing production", status: "Delivered", code: "200", time: "12 sec ago", duration: "184 ms" },
  { id: "dlv_8f2a90", event: "customer.subscription.updated", endpoint: "CRM sync", status: "Retrying", code: "503", time: "48 sec ago", duration: "2.4 s" },
  { id: "dlv_8f2a8f", event: "checkout.session.completed", endpoint: "Analytics pipeline", status: "Delivered", code: "202", time: "2 min ago", duration: "96 ms" },
  { id: "dlv_8f2a8e", event: "invoice.created", endpoint: "Billing production", status: "Failed", code: "504", time: "4 min ago", duration: "10.0 s" },
];

const navGroups: { label: string; items: { label: string; icon: LucideIcon; active?: boolean; count?: string }[] }[] = [
  { label: "WORKSPACE", items: [{ label: "Overview", icon: Activity, active: true }, { label: "Events", icon: RadioTower }, { label: "Endpoints", icon: Globe2 }, { label: "Deliveries", icon: Webhook }] },
  { label: "OPERATIONS", items: [{ label: "Retry queue", icon: Clock3, count: "03" }, { label: "Dead-letter queue", icon: GitBranch }] },
];

function Status({ status }: { status: string }) {
  const tone = status === "Delivered" ? "success" : status === "Retrying" ? "warning" : "danger";
  return <span className={`status status-${tone}`}><span className="status-dot" />{status}</span>;
}

export default async function Home() {
  let userEmail = "Preview account";
  let workspaceName = "Demo workspace";
  let role = "Preview";
  const supabase = await createClient();
  const { data: { user } } = await supabase.auth.getUser();
  if (user) {
    userEmail = user.email ?? "Signed-in user";
    const { data: membership } = await supabase
      .from("workspace_members")
      .select("role, workspace_id")
      .eq("user_id", user.id)
      .limit(1)
      .maybeSingle();
    if (membership) {
      role = membership.role;
      const { data: workspace } = await supabase
        .from("workspaces")
        .select("name")
        .eq("id", membership.workspace_id)
        .maybeSingle();
      workspaceName = workspace?.name ?? "Workspace";
    }
  }
  return (
    <main className="app-frame">
      <aside className="sidebar">
        <Link className="brand" href="/" aria-label="Rabbit Forge home">
          <Image className="brand-mark" src="/rabbit-forge-logo.svg" alt="" width={29} height={29} priority />
          <span>rabbit<span className="brand-light">forge</span><sup>®</sup></span>
        </Link>

        <div className="workspace-switcher" aria-label="Current workspace">
          <span className="workspace-avatar">A</span>
          <span className="workspace-copy"><strong>{workspaceName}</strong><small>{role} workspace</small></span>
          <span className="chevron">⌄</span>
        </div>

        <div className="sidebar-nav">
          {navGroups.map((group) => (
            <section className="nav-group" key={group.label}>
              <p className="nav-heading">{group.label}</p>
              {group.items.map(({ label, icon: Icon, active, count }) => (
                <div className={`nav-link ${active ? "active" : ""}`} aria-disabled={!active} key={label}>
                  <Icon size={16} strokeWidth={1.8} />
                  <span>{label}</span>
                  {count ? <span className="nav-count">{count}</span> : null}
                </div>
              ))}
            </section>
          ))}
        </div>

        <div className="sidebar-bottom">
          <div className="nav-link" aria-disabled="true" aria-label="Settings unavailable"><Settings2 size={16} /><span>Settings</span></div>
          <a className="nav-link" href="https://github.com/saifholsekar21-ops/rabbit-forge" aria-label="Documentation and source repository"><CircleHelp size={16} /><span>Documentation</span></a>
          <div className="user-card">
            <div className="user-avatar">SH</div>
            <div className="user-copy"><strong>{role}</strong><small>{userEmail}</small></div>
            <span className="more">···</span>
          </div>
        </div>
      </aside>

      <section className="main-panel">
        <header className="topbar">
          <div className="breadcrumbs"><span>{workspaceName}</span><span className="crumb-sep">/</span><strong>Overview</strong></div>
          <div className="topbar-actions">
            <span className="environment"><i />Demo environment</span>
            {userEmail === "Preview account" ? <Link className="sign-in-link" href="/login">Sign in</Link> : <form action={signOut}><button className="sign-in-link" type="submit">Sign out</button></form>}
            <button className="icon-button" aria-label="Search (coming soon)" disabled title="Search is not connected yet"><Search size={17} /></button>
            <button className="icon-button command-key" aria-label="Command menu (coming soon)" disabled title="Command menu is not connected yet"><Command size={16} /><kbd>K</kbd></button>
            <div className="top-avatar">SH</div>
          </div>
        </header>

        <div className="content">
          <div className="page-heading">
            <div>
              <div className="eyebrow"><span className="eyebrow-line" />WORKSPACE OVERVIEW</div>
              <h1>Good evening.</h1>
              <p className="page-subtitle">A clear view of every event moving through your infrastructure.</p>
            </div>
            <button className="primary-button" disabled title="Endpoint management is part of the next implementation milestone"><Plus size={16} /> Create endpoint</button>
          </div>

          <div className="notice">
            <div className="notice-icon"><ShieldCheck size={17} /></div>
            <div><strong>You&apos;re viewing the product preview</strong><p>Metrics and deliveries below are sample data. Connect a backend to see live traffic.</p></div>
            <span className="preview-tag">PREVIEW</span>
          </div>

          <div className="section-topline"><h2>Activity snapshot</h2><span>LAST 24 HOURS <span className="muted-dot">·</span> SAMPLE DATA</span></div>
          <div className="metrics-grid">
            <article className="metric-card">
              <div className="metric-label"><span>Events received</span><RadioTower size={16} /></div>
              <div className="metric-value">24,891</div>
              <div className="metric-foot"><span className="trend-up"><ArrowUpRight size={14} /> 12.8%</span><span>vs. previous period</span></div>
              <div className="sparkline spark-one"><i /><i /><i /><i /><i /><i /><i /><i /><i /><i /><i /><i /></div>
            </article>
            <article className="metric-card">
              <div className="metric-label"><span>Successful deliveries</span><ArrowUpRightFromSquare size={15} /></div>
              <div className="metric-value">98.42<span className="metric-unit">%</span></div>
              <div className="metric-foot"><span className="trend-up"><ArrowUpRight size={14} /> 0.6%</span><span>delivery success rate</span></div>
              <div className="progress-track"><span style={{ width: "98.42%" }} /></div>
            </article>
            <article className="metric-card">
              <div className="metric-label"><span>Awaiting retry</span><Clock3 size={16} /></div>
              <div className="metric-value">03</div>
              <div className="metric-foot"><span className="trend-neutral">Within limits</span><span>next retry scheduled</span></div>
              <div className="retry-bars"><i /><i /><i /><i /><i /><i /><i /><i /><i /><i /></div>
            </article>
            <article className="metric-card">
              <div className="metric-label"><span>Failed deliveries</span><ArrowDownRight size={16} /></div>
              <div className="metric-value">17</div>
              <div className="metric-foot"><span className="trend-down">0.07%</span><span>of all attempts</span></div>
              <div className="failure-line"><span /><span /><span /><span /><span /><span /><span /><span /><span /><span /><span /><span /></div>
            </article>
          </div>

          <div className="section-topline delivery-heading"><div><h2>Recent deliveries</h2><p>Inspect the latest attempts across your endpoints.</p></div><span className="text-link" aria-disabled="true" title="Delivery history is not connected in this preview">Delivery history unavailable in preview</span></div>
          <div className="table-card">
            <div className="table-toolbar"><div className="table-title"><span className="live-indicator" />Delivery log <span className="table-count">4 sample records</span></div><button className="filter-button" disabled title="Filtering will be enabled when live delivery data is connected"><Settings2 size={14} /> Filters</button></div>
            <div className="table-scroll">
              <table>
                <thead><tr><th>EVENT</th><th>ENDPOINT</th><th>STATUS</th><th>HTTP</th><th>WHEN</th><th>DURATION</th></tr></thead>
                <tbody>
                  {deliveries.map((item) => (
                    <tr key={item.id}>
                      <td><div className="event-cell"><span className="event-icon"><Webhook size={14} /></span><div><strong>{item.event}</strong><small>{item.id}</small></div></div></td>
                      <td className="endpoint-cell">{item.endpoint}</td>
                      <td><Status status={item.status} /></td>
                      <td><span className={`http-code ${item.status === "Delivered" ? "http-ok" : "http-error"}`}>{item.code}</span></td>
                      <td className="time-cell">{item.time}</td>
                      <td className="duration-cell">{item.duration}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <div className="table-footer"><span>Showing sample records for layout preview</span><span className="pagination">01 <span>/</span> 01</span></div>
          </div>

          <footer className="page-footer"><span>Rabbit Forge <span className="footer-sep">·</span> Developer preview</span><span>Built for reliable event delivery <span className="footer-sep">·</span> <a href="https://github.com/saifholsekar21-ops/rabbit-forge">GitHub <ArrowUpRight size={11} /></a></span></footer>
        </div>
      </section>
    </main>
  );
}
