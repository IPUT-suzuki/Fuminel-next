-- 利用者が外した端末。ここにも `devices` にも無い端末は、控えから戻したときなどに、登録だけが消えている。
create table fuminel.removed (
  account uuid not null references fuminel.accounts on delete cascade,
  id bigint not null,
  primary key (account, id)
);
alter table fuminel.removed enable row level security;

-- 利用者が完全に消した文書。離れていた端末が送り直しても戻らないように、行だけを残す。
alter table fuminel.docs add column erased boolean not null default false;

-- `base` 番のまとまりの照合値（SHA-256 の初めの8バイト）。まとまりを消したあとも、端末が、
-- 控えから戻されていないかを確かめるのに使う。
alter table fuminel.docs add column base_mark bytea;

-- 中身の無い行もデータベースの場所を使うので、文書、送り手、まとまり、部分の1行を、256バイトとして数える。

-- 容量は、どの関数でも、終わったときに `space` を超えない。`space` を下げたあとは、減らすことだけを受け付ける。
--
-- push と fold は、番号が続きでなければ -1、容量を超えるなら -2、消した文書なら -3 を返す。
create or replace function fuminel.push(
  an_account uuid, a_doc bigint, a_device bigint, a_count bigint, some_bytes bytea
) returns bigint language plpgsql set search_path = '' as $$
declare
  size bigint := octet_length(some_bytes) + 256;
  last bigint;
  new_seq bigint;
begin
  perform 1 from fuminel.accounts where id = an_account for update;
  if not found then return -2; end if;
  if exists (select 1 from fuminel.docs where account = an_account and id = a_doc and erased) then
    return -3;
  end if;

  select s.count into last from fuminel.senders s
    where s.account = an_account and s.doc = a_doc and s.device = a_device;
  if a_count <> coalesce(last, 0) + 1 then return -1; end if;

  if last is null then size := size + 256; end if;
  if not exists (select 1 from fuminel.docs where account = an_account and id = a_doc) then
    size := size + 256;
  end if;
  update fuminel.accounts set used = used + size where id = an_account and used + size <= space;
  if not found then return -2; end if;

  insert into fuminel.docs as d (account, id, head) values (an_account, a_doc, 1)
    on conflict (account, id) do update set head = d.head + 1
    returning head into new_seq;
  insert into fuminel.senders as s (account, doc, device, count)
    values (an_account, a_doc, a_device, a_count)
    on conflict (account, doc, device) do update set count = excluded.count;
  insert into fuminel.batches (account, doc, seq, device, count, bytes)
    values (an_account, a_doc, new_seq, a_device, a_count, some_bytes);
  return new_seq;
end $$;

create or replace function fuminel.compact(
  an_account uuid, a_doc bigint, old_base bigint, new_base bigint, tags bytea[], contents bytea[],
  new_manifest bytea
) returns bigint language plpgsql set search_path = '' as $$
declare
  before bigint;
  after bigint;
  new_mark bytea;
begin
  perform 1 from fuminel.accounts where id = an_account for update;
  perform 1 from fuminel.docs
    where account = an_account and id = a_doc
      and base = old_base and new_base > old_base and new_base <= head and not erased
    for update;
  if not found then return -1; end if;

  select octet_length(d.manifest) into before from fuminel.docs d
    where d.account = an_account and d.id = a_doc;
  before := before + (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 256), 0)
    from fuminel.parts p
    where p.account = an_account and p.doc = a_doc and p.tag = any (tags));
  before := before + (select coalesce(sum(octet_length(b.bytes) + 256), 0) from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq <= new_base);
  select coalesce(sum(coalesce(octet_length(n.bytes), 0) + 256), 0) + octet_length(new_manifest)
    into after from unnest(tags, contents) as n (tag, bytes)
    where n.bytes is not null or exists (select 1 from fuminel.parts p
      where p.account = an_account and p.doc = a_doc and p.tag = n.tag);

  -- 減る分には、いっぱいでも受け付ける。
  update fuminel.accounts set used = used - before + after
    where id = an_account and (after <= before or used - before + after <= space);
  if not found then return -2; end if;

  insert into fuminel.parts (account, doc, tag, seq, bytes)
    select an_account, a_doc, n.tag, new_base, n.bytes from unnest(tags, contents) as n (tag, bytes)
    -- 初めから無いものは、消えたことを伝えなくてよい。
    where n.bytes is not null or exists (select 1 from fuminel.parts p
      where p.account = an_account and p.doc = a_doc and p.tag = n.tag)
    on conflict (account, doc, tag) do update set seq = excluded.seq, bytes = excluded.bytes;
  select substr(sha256(b.bytes), 1, 8) into new_mark from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq = new_base;
  delete from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq <= new_base;
  update fuminel.docs set base = new_base, manifest = new_manifest, base_mark = new_mark
    where account = an_account and id = a_doc;
  return 0;
end $$;

-- 変更のまとまりを残し、同時に、部分をそこまでの変更を当てたものに替える。まとまりをそのまま足す場所が無くても、
-- 替えたあとで容量に収まればよい。残せたら 0。
create function fuminel.fold(
  an_account uuid, a_doc bigint, a_device bigint, a_count bigint, some_bytes bytea,
  old_base bigint, new_base bigint, tags bytea[], contents bytea[], new_manifest bytea
) returns bigint language plpgsql set search_path = '' as $$
declare
  size bigint := octet_length(some_bytes) + 256;
  code bigint;
  last bigint;
  now_head bigint;
  before bigint;
begin
  select used into before from fuminel.accounts where id = an_account for update;
  if not found then return -2; end if;
  if exists (select 1 from fuminel.docs where account = an_account and id = a_doc and erased) then
    return -3;
  end if;
  select s.count into last from fuminel.senders s
    where s.account = an_account and s.doc = a_doc and s.device = a_device;
  select d.head into now_head from fuminel.docs d where d.account = an_account and d.id = a_doc;
  if a_count <> coalesce(last, 0) + 1 or new_base <> coalesce(now_head, 0) + 1 then return -1; end if;
  if last is null then size := size + 256; end if;
  if now_head is null then size := size + 256; end if;

  begin
    -- いったん足してから替える。収まらなければ、足す前に戻す。
    update fuminel.accounts set used = used + size where id = an_account;
    insert into fuminel.docs as d (account, id, head) values (an_account, a_doc, 1)
      on conflict (account, id) do update set head = d.head + 1;
    insert into fuminel.senders as s (account, doc, device, count)
      values (an_account, a_doc, a_device, a_count)
      on conflict (account, doc, device) do update set count = excluded.count;
    insert into fuminel.batches (account, doc, seq, device, count, bytes)
      values (an_account, a_doc, new_base, a_device, a_count, some_bytes);
    code := fuminel.compact(an_account, a_doc, old_base, new_base, tags, contents, new_manifest);
    if code = 0 and not exists (select 1 from fuminel.accounts
      where id = an_account and used <= greatest(space, before)) then code := -2; end if;
    if code < 0 then raise exception 'fold' using errcode = 'FU001'; end if;
  exception when sqlstate 'FU001' then
    return code;
  end;
  return 0;
end $$;

-- 文書を完全に消す。消したら `true`。もう無ければ、何もしない。
create function fuminel.erase(an_account uuid, a_doc bigint)
  returns boolean language plpgsql set search_path = '' as $$
declare
  freed bigint;
begin
  perform 1 from fuminel.accounts where id = an_account for update;
  select octet_length(d.manifest) into freed from fuminel.docs d
    where d.account = an_account and d.id = a_doc and not d.erased;
  if not found then return false; end if;
  freed := freed
    + (select coalesce(sum(octet_length(b.bytes) + 256), 0) from fuminel.batches b
        where b.account = an_account and b.doc = a_doc)
    + (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 256), 0) from fuminel.parts p
        where p.account = an_account and p.doc = a_doc)
    + (select count(*) * 256 from fuminel.senders s where s.account = an_account and s.doc = a_doc);
  delete from fuminel.batches b where b.account = an_account and b.doc = a_doc;
  delete from fuminel.parts p where p.account = an_account and p.doc = a_doc;
  delete from fuminel.senders s where s.account = an_account and s.doc = a_doc;
  update fuminel.docs set erased = true, head = 0, base = 0, manifest = '', base_mark = null
    where account = an_account and id = a_doc;
  update fuminel.accounts set used = used - freed where id = an_account;
  return true;
end $$;

update fuminel.accounts a set used =
  (select coalesce(sum(octet_length(b.bytes) + 256), 0) from fuminel.batches b where b.account = a.id)
  + (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 256), 0) from fuminel.parts p where p.account = a.id)
  + (select coalesce(sum(octet_length(d.manifest) + 256), 0) from fuminel.docs d where d.account = a.id)
  + (select count(*) * 256 from fuminel.senders s where s.account = a.id);

revoke all on all functions in schema fuminel from public;
