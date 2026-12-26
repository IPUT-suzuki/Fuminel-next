-- 保存を、変更のまとまりを1行足すだけにする。
--
-- 文書のいちばん新しい番号、端末ごとの何回目か、使用量は、保存のたびには書かない。サーバーが覚えておき、忘れたら
-- まとまりの行から読み直す（`apps/server/src/ledger.rs`）。まとまりを消すとき（compact）に、そこまでの分を残す。

alter table fuminel.docs
  -- まとまりを除いた、この文書の使用量。行の分の256バイトを含む
  add column size bigint not null default 256,
  -- 部分に替えて消したまとまりの、`total`
  add column folded bigint not null default 0;

-- この文書に残した、すべてのまとまりの大きさの合計。消したものも含み、減ることは無い
alter table fuminel.batches add column total bigint;

update fuminel.batches b set total = t.total
  from (select account, doc, seq,
               sum(octet_length(bytes) + 256) over (partition by account, doc order by seq) as total
          from fuminel.batches) t
 where b.account = t.account and b.doc = t.doc and b.seq = t.seq;
alter table fuminel.batches alter column total set not null;

update fuminel.docs d set size = 256 + octet_length(d.manifest)
  + (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 256), 0) from fuminel.parts p
      where p.account = d.account and p.doc = d.id)
  + (select count(*) * 256 from fuminel.senders s where s.account = d.account and s.doc = d.id);

drop function fuminel.push_counted;
drop function fuminel.push;
drop function fuminel.compact;
drop function fuminel.fold;
drop function fuminel.erase;
alter table fuminel.docs drop column head;
alter table fuminel.accounts drop column used;

-- 文書ごとの、いまの様子。使用量は size + total - folded。
create view fuminel.ledger as
  select d.account, d.id as doc, d.erased, d.base, d.size, d.folded,
         octet_length(d.manifest)::bigint as manifest,
         coalesce(b.seq, d.base) as head,
         coalesce(b.total, d.folded) as total,
         coalesce(b.mark, d.base_mark) as mark
    from fuminel.docs d
    left join lateral (select b.seq, b.total, b.mark from fuminel.batches b
                        where b.account = d.account and b.doc = d.id
                        order by b.seq desc limit 1) b on true;

-- 部分を、new_base 番までの変更を当てたものに替え、もう要らない変更を消す。`spare` は、空いている容量。
-- ほかの端末が先に替えていたら -1、容量を超えるなら -2、替えたら 0 を `code` に返す。`grown` は、使用量の増えた分。
create function fuminel.compact(
  an_account uuid, a_doc bigint, old_base bigint, new_base bigint, tags bytea[], contents bytea[],
  new_manifest bytea, spare bigint,
  out code bigint, out new_size bigint, out new_folded bigint, out grown bigint
) language plpgsql set search_path = '' as $$
declare
  here record;
  last record;
begin
  select d.size, d.folded, octet_length(d.manifest) as manifest into here from fuminel.docs d
    where d.account = an_account and d.id = a_doc and d.base = old_base and not d.erased
    for update;
  if not found then code := -1; return; end if;
  select b.total, b.mark into last from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq = new_base and new_base > old_base;
  if not found then code := -1; return; end if;

  new_folded := last.total;
  new_size := here.size - here.manifest + octet_length(new_manifest)
    - (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 256), 0) from fuminel.parts p
        where p.account = an_account and p.doc = a_doc and p.tag = any (tags))
    + (select coalesce(sum(coalesce(octet_length(n.bytes), 0) + 256), 0)
         from unnest(tags, contents) as n (tag, bytes)
        where n.bytes is not null or exists (select 1 from fuminel.parts p
          where p.account = an_account and p.doc = a_doc and p.tag = n.tag))
    + 256 * (select count(distinct b.device) from fuminel.batches b
              where b.account = an_account and b.doc = a_doc and b.seq <= new_base
                and not exists (select 1 from fuminel.senders s
                  where s.account = an_account and s.doc = a_doc and s.device = b.device));
  grown := (new_size - here.size) - (new_folded - here.folded);
  -- 減る分には、いっぱいでも受け付ける。
  if grown > 0 and grown > spare then code := -2; return; end if;

  insert into fuminel.senders as s (account, doc, device, count)
    select an_account, a_doc, b.device, max(b.count) from fuminel.batches b
     where b.account = an_account and b.doc = a_doc and b.seq <= new_base group by b.device
    on conflict (account, doc, device) do update set count = excluded.count;
  insert into fuminel.parts (account, doc, tag, seq, bytes)
    select an_account, a_doc, n.tag, new_base, n.bytes from unnest(tags, contents) as n (tag, bytes)
    -- 初めから無いものは、消えたことを伝えなくてよい。
    where n.bytes is not null or exists (select 1 from fuminel.parts p
      where p.account = an_account and p.doc = a_doc and p.tag = n.tag)
    on conflict (account, doc, tag) do update set seq = excluded.seq, bytes = excluded.bytes;
  delete from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq <= new_base;
  update fuminel.docs d
    set base = new_base, manifest = new_manifest, base_mark = last.mark, size = new_size,
        folded = new_folded
    where d.account = an_account and d.id = a_doc;
  code := 0;
end $$;

-- 変更のまとまりを `new_base` 番として残し、同時に、部分をそこまでの変更を当てたものに替える。まとまりをそのまま
-- 足す場所が無くても、替えたあとで容量に収まればよい。返すものは `compact` と同じ。
create function fuminel.fold(
  an_account uuid, a_doc bigint, a_device bigint, a_count bigint, a_total bigint, some_bytes bytea,
  old_base bigint, new_base bigint, tags bytea[], contents bytea[], new_manifest bytea, spare bigint,
  out code bigint, out new_size bigint, out new_folded bigint
) language plpgsql set search_path = '' as $$
declare
  added bigint := octet_length(some_bytes) + 256;
  done record;
begin
  -- いったん足してから替える。収まらなければ、足す前に戻す。
  if new_base = 1 then
    insert into fuminel.docs (account, id) values (an_account, a_doc) on conflict do nothing;
    added := added + 256;
  end if;
  insert into fuminel.batches (account, doc, seq, device, count, total, bytes)
    values (an_account, a_doc, new_base, a_device, a_count, a_total, some_bytes);
  select * into done
    from fuminel.compact(an_account, a_doc, old_base, new_base, tags, contents, new_manifest, null);
  code := done.code;
  if code = 0 and added + done.grown > greatest(spare, 0) then code := -2; end if;
  if code < 0 then raise exception 'fold' using errcode = 'FU001'; end if;
  new_size := done.new_size;
  new_folded := done.new_folded;
exception when sqlstate 'FU001' then
  -- 足したものは、ここに来る前に消えている。
  return;
end $$;

-- 文書を完全に消す。離れていた端末が送り直しても戻らないように、行だけを残す。
create function fuminel.erase(an_account uuid, a_doc bigint)
  returns void language plpgsql set search_path = '' as $$
begin
  update fuminel.docs set erased = true, base = 0, manifest = '', base_mark = null, size = 256,
    folded = 0 where account = an_account and id = a_doc;
  delete from fuminel.batches b where b.account = an_account and b.doc = a_doc;
  delete from fuminel.parts p where p.account = an_account and p.doc = a_doc;
  delete from fuminel.senders s where s.account = an_account and s.doc = a_doc;
end $$;

revoke all on all functions in schema fuminel from public;
