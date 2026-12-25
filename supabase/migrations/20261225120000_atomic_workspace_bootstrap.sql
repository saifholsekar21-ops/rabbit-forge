-- Atomic workspace bootstrap: caller identity is taken only from auth.uid().
create or replace function public.create_workspace_for_current_user(p_name text,p_slug text)
returns uuid language plpgsql security invoker set search_path = '' as $$
declare uid uuid := auth.uid(); wid uuid;
begin
 if uid is null then raise exception using errcode='42501',message='Authentication required'; end if;
 if p_name is null or char_length(btrim(p_name)) not between 2 and 80 or p_slug is null or char_length(p_slug) not between 2 and 80 or p_slug !~ '^[a-z0-9]+(-[a-z0-9]+)*$' then raise exception using errcode='22023',message='Invalid workspace name'; end if;
 insert into public.workspaces(name,slug,owner_id) values(btrim(p_name),p_slug,uid) returning id into wid;
 insert into public.workspace_members(workspace_id,user_id,role) values(wid,uid,'owner');
 return wid;
end $$;
revoke all on function public.create_workspace_for_current_user(text,text) from public,anon;
grant execute on function public.create_workspace_for_current_user(text,text) to authenticated;