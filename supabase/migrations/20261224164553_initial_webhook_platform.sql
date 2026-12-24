-- Rabbit Forge initial multi-tenant webhook delivery schema.
-- PostgreSQL is the durable queue; delivery is at-least-once, never exactly-once.

create schema if not exists private;
revoke all on schema private from public, anon;
grant usage on schema private to authenticated;

create type public.workspace_role as enum ('owner', 'admin', 'developer', 'viewer');
create type public.delivery_status as enum ('pending', 'processing', 'delivered', 'retrying', 'dead_lettered');
create type public.outbox_status as enum ('pending', 'processing', 'completed', 'dead_lettered');

create table public.workspaces (
  id uuid primary key default gen_random_uuid(),
  name text not null check (char_length(name) between 2 and 80),
  slug text not null unique check (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
  owner_id uuid not null references auth.users(id) on delete restrict,
  created_at timestamptz not null default now()
);

create table public.workspace_members (
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  user_id uuid not null references auth.users(id) on delete cascade,
  role public.workspace_role not null default 'developer',
  invited_by uuid references auth.users(id) on delete set null,
  created_at timestamptz not null default now(),
  primary key (workspace_id, user_id)
);

create table public.api_keys (
  id uuid primary key default gen_random_uuid(),
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  name text not null check (char_length(name) between 2 and 80),
  prefix text not null,
  key_hash bytea not null unique,
  created_by uuid not null references auth.users(id),
  last_used_at timestamptz,
  revoked_at timestamptz,
  created_at timestamptz not null default now()
);

create table public.endpoints (
  id uuid primary key default gen_random_uuid(),
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  name text not null check (char_length(name) between 2 and 100),
  url text not null,
  enabled boolean not null default true,
  subscribed_events text[] not null default array['*']::text[],
  signing_secret_ciphertext bytea not null,
  signing_secret_nonce bytea not null,
  secret_version integer not null default 1 check (secret_version > 0),
  created_by uuid not null references auth.users(id),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table public.events (
  id uuid primary key default gen_random_uuid(),
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  event_type text not null check (char_length(event_type) between 1 and 200),
  idempotency_key text not null check (char_length(idempotency_key) between 1 and 200),
  payload jsonb not null,
  payload_sha256 bytea not null,
  accepted_at timestamptz not null default now(),
  unique (workspace_id, idempotency_key)
);

create table public.deliveries (
  id uuid primary key default gen_random_uuid(),
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  event_id uuid not null references public.events(id) on delete cascade,
  endpoint_id uuid not null references public.endpoints(id) on delete restrict,
  status public.delivery_status not null default 'pending',
  attempt_count integer not null default 0 check (attempt_count >= 0),
  max_attempts integer not null default 8 check (max_attempts between 1 and 20),
  next_attempt_at timestamptz not null default now(),
  lease_until timestamptz,
  lease_token uuid,
  last_status_code integer,
  last_error text,
  delivered_at timestamptz,
  created_at timestamptz not null default now(),
  unique (event_id, endpoint_id)
);

create table public.outbox (
  id bigserial primary key,
  delivery_id uuid not null references public.deliveries(id) on delete cascade,
  status public.outbox_status not null default 'pending',
  available_at timestamptz not null default now(),
  lease_until timestamptz,
  lease_token uuid,
  worker_id text,
  created_at timestamptz not null default now()
);

create table public.delivery_attempts (
  id uuid primary key default gen_random_uuid(),
  delivery_id uuid not null references public.deliveries(id) on delete cascade,
  attempt_number integer not null check (attempt_number > 0),
  status text not null check (status in ('delivered', 'retrying', 'failed')),
  status_code integer,
  duration_ms integer check (duration_ms is null or duration_ms >= 0),
  response_excerpt text,
  error text,
  attempted_at timestamptz not null default now(),
  unique (delivery_id, attempt_number)
);

create table public.dead_letters (
  id uuid primary key default gen_random_uuid(),
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  delivery_id uuid not null unique references public.deliveries(id) on delete cascade,
  reason text not null,
  created_at timestamptz not null default now(),
  replayed_at timestamptz,
  replayed_by uuid references auth.users(id)
);

create table public.audit_logs (
  id bigserial primary key,
  workspace_id uuid not null references public.workspaces(id) on delete cascade,
  actor_id uuid references auth.users(id) on delete set null,
  action text not null,
  resource_type text not null,
  resource_id uuid,
  metadata jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now()
);

create index workspace_members_user_idx on public.workspace_members(user_id, workspace_id);
create index api_keys_workspace_active_idx on public.api_keys(workspace_id) where revoked_at is null;
create index endpoints_workspace_enabled_idx on public.endpoints(workspace_id) where enabled;
create index events_workspace_accepted_idx on public.events(workspace_id, accepted_at desc);
create index deliveries_due_idx on public.deliveries(next_attempt_at) where status in ('pending', 'retrying');
create index deliveries_workspace_created_idx on public.deliveries(workspace_id, created_at desc);
create index outbox_claim_idx on public.outbox(available_at, id) where status = 'pending';
create index outbox_expired_lease_idx on public.outbox(lease_until) where status = 'processing';
create index attempts_delivery_idx on public.delivery_attempts(delivery_id, attempt_number desc);
create index dead_letters_workspace_idx on public.dead_letters(workspace_id, created_at desc);
create index audit_logs_workspace_idx on public.audit_logs(workspace_id, created_at desc);
create index dead_letters_delivery_history_idx on public.dead_letters(delivery_id, created_at desc);

-- These helpers are intentionally in a non-exposed schema. They are SECURITY DEFINER
-- only to avoid recursive RLS when policies inspect workspace_members. auth.uid()
-- is still checked inside every helper; execution is restricted to authenticated.
create or replace function private.is_workspace_member(target_workspace uuid)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
  select (select auth.uid()) is not null
    and exists (
      select 1 from public.workspace_members wm
      where wm.workspace_id = target_workspace
        and wm.user_id = (select auth.uid())
    );
$$;

create or replace function private.has_workspace_role(
  target_workspace uuid,
  allowed_roles public.workspace_role[]
)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
  select (select auth.uid()) is not null
    and exists (
      select 1 from public.workspace_members wm
      where wm.workspace_id = target_workspace
        and wm.user_id = (select auth.uid())
        and wm.role = any(allowed_roles)
    );
$$;

revoke all on function private.is_workspace_member(uuid) from public, anon;
revoke all on function private.has_workspace_role(uuid, public.workspace_role[]) from public, anon;
grant execute on function private.is_workspace_member(uuid) to authenticated;
grant execute on function private.has_workspace_role(uuid, public.workspace_role[]) to authenticated;

alter table public.workspaces enable row level security;
alter table public.workspace_members enable row level security;
alter table public.api_keys enable row level security;
alter table public.endpoints enable row level security;
alter table public.events enable row level security;
alter table public.deliveries enable row level security;
alter table public.outbox enable row level security;
alter table public.delivery_attempts enable row level security;
alter table public.dead_letters enable row level security;
alter table public.audit_logs enable row level security;

create policy "workspace members can read workspace"
on public.workspaces for select to authenticated
using (owner_id = (select auth.uid()) or private.is_workspace_member(id));

create policy "users can create owned workspaces"
on public.workspaces for insert to authenticated
with check (owner_id = (select auth.uid()));

create policy "workspace admins can update workspace"
on public.workspaces for update to authenticated
using (private.has_workspace_role(id, array['owner','admin']::public.workspace_role[]))
with check (private.has_workspace_role(id, array['owner','admin']::public.workspace_role[]));

create policy "members can read workspace membership"
on public.workspace_members for select to authenticated
using (private.is_workspace_member(workspace_id));

create policy "workspace owner can add initial owner membership"
on public.workspace_members for insert to authenticated
with check (
  user_id = (select auth.uid())
  and role = 'owner'
  and exists (
    select 1 from public.workspaces w
    where w.id = workspace_id and w.owner_id = (select auth.uid())
  )
);

create policy "admins can add non-owner members"
on public.workspace_members for insert to authenticated
with check (
  role in ('admin','developer','viewer')
  and private.has_workspace_role(workspace_id, array['owner','admin']::public.workspace_role[])
);

create policy "admins can update non-owner members"
on public.workspace_members for update to authenticated
using (
  role <> 'owner'
  and private.has_workspace_role(workspace_id, array['owner','admin']::public.workspace_role[])
)
with check (
  role <> 'owner'
  and private.has_workspace_role(workspace_id, array['owner','admin']::public.workspace_role[])
);

create policy "admins can remove non-owner members"
on public.workspace_members for delete to authenticated
using (
  role <> 'owner'
  and private.has_workspace_role(workspace_id, array['owner','admin']::public.workspace_role[])
);

create policy "members can read endpoints"
on public.endpoints for select to authenticated
using (private.is_workspace_member(workspace_id));

create policy "developers can read events"
on public.events for select to authenticated
using (private.is_workspace_member(workspace_id));

create policy "members can read deliveries"
on public.deliveries for select to authenticated
using (private.is_workspace_member(workspace_id));

create policy "members can read delivery attempts"
on public.delivery_attempts for select to authenticated
using (
  exists (
    select 1 from public.deliveries d
    where d.id = delivery_id and private.is_workspace_member(d.workspace_id)
  )
);

create policy "members can read dead letters"
on public.dead_letters for select to authenticated
using (private.is_workspace_member(workspace_id));

create policy "admins can read audit logs"
on public.audit_logs for select to authenticated
using (private.has_workspace_role(workspace_id, array['owner','admin']::public.workspace_role[]));

-- Start from no browser privileges, even on projects that automatically grant
-- Data API access to newly created public tables. Then grant only the operations
-- used by the dashboard. The encrypted signing-secret columns remain inaccessible.
revoke all on public.workspaces, public.workspace_members, public.api_keys,
  public.endpoints, public.events, public.deliveries, public.outbox,
  public.delivery_attempts, public.dead_letters, public.audit_logs
  from anon, authenticated;

grant select on public.workspaces, public.workspace_members,
  public.events, public.deliveries, public.delivery_attempts, public.dead_letters
  to authenticated;
grant select (id, workspace_id, name, url, enabled, subscribed_events, secret_version, created_by, created_at, updated_at)
  on public.endpoints to authenticated;
grant insert on public.workspaces, public.workspace_members to authenticated;
grant update on public.workspaces to authenticated;
grant update, delete on public.workspace_members to authenticated;
grant select on public.audit_logs to authenticated;

-- Workspace creation is a two-step transaction from the signed-in client:
-- INSERT workspaces(owner_id = auth.uid()), then INSERT workspace_members(role='owner').
