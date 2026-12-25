-- Create the initial workspace in the same transaction as the Supabase Auth user.
-- A failure (including a duplicate slug) aborts auth.users insertion as well, preventing
-- an orphan account. Metadata is only input data; ownership always comes from NEW.id.
create or replace function public.handle_new_rabbit_forge_user()
returns trigger
language plpgsql
security definer
set search_path = ''
as $$
declare
  workspace_name text := btrim(coalesce(new.raw_user_meta_data ->> 'workspace_name', ''));
  workspace_slug text := coalesce(new.raw_user_meta_data ->> 'workspace_slug', '');
  workspace_id uuid;
begin
  if workspace_name = '' and workspace_slug = '' then
    return new;
  end if;
  if char_length(workspace_name) not between 2 and 80
     or char_length(workspace_slug) not between 2 and 80
     or workspace_slug !~ '^[a-z0-9]+(-[a-z0-9]+)*$' then
    raise exception using errcode = '22023', message = 'Invalid initial workspace details';
  end if;

  insert into public.workspaces(name, slug, owner_id)
  values (workspace_name, workspace_slug, new.id)
  returning id into workspace_id;

  insert into public.workspace_members(workspace_id, user_id, role)
  values (workspace_id, new.id, 'owner');

  return new;
end;
$$;

drop trigger if exists on_auth_user_created_rabbit_forge on auth.users;
create trigger on_auth_user_created_rabbit_forge
after insert on auth.users
for each row execute function public.handle_new_rabbit_forge_user();

revoke all on function public.handle_new_rabbit_forge_user() from public, anon, authenticated;
