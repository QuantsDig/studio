# -*- coding: utf-8 -*-
"""English texts for pit_check.py (`--lang en`). The Japanese text of each message is the key, as it is written in
pit_check.py; the English is the value (the same %-placeholders in the same order). pit_check.py is the original: when a
Japanese message changes, change its key here (the test `i18n_catalog_test.py` fails until the two agree)."""

import re

EN = {
    '\n# import alt で使えるか(上の合否とは別)': '\n# can it be used in `import alt` (separate from the verdict above)',
    '  プロバイダーの名前 %s に - がある。取り込み先の名前も - を含み、Strategy の import alt には書けない(QQL の series_rows は読める)。import alt で使うなら、- を使わず _ の名前にする(手引き 3.)': '  The provider name %s has a `-`. The name of the place the rows are taken into has it too, and cannot be written in `import alt` of a Strategy (`series_rows` of QQL reads it). To use it in `import alt`, use `_` and not `-` in the name (the guide, 3.)',
    '\n# 過去の試算で使えるか(上の合否とは別。最後に全期間を読んだ答え %d 行について)': '\n# can it be used in past trials (separate from the verdict above; about the %d rows of the last answer that read the whole period)',
    '  公表時刻つき %d 行・公表時刻なし %d 行': '  %d rows with a publication time, %d rows without',
    '  どの行も公表時刻を持つ。過去分として取り込んでも、その公表時刻から、時点を指定した読みに出る(公表時刻が取得元の事実かは、この検査では分からない。C6 の行を見る)': "  Every row has a publication time. Taken in as past data, each row shows up in a read at a given point in time from its publication time (this check cannot tell whether the publication times are the source's facts; see the C6 line)",
    '  公表時刻つきの行が1行も無い。': '  There is not one row with a publication time.',
    '  - 公表時刻の無い行は、過去分として取り込む場合(最初の取り込みが最後まで届く前の行、期間を指定して読み直した行)、保存されても、時点を指定した読み(QQL の as_of、Strategy の import alt)には出ない': '  - A row without a publication time, when taken in as past data (rows before the first intake has reached its end, and rows read again for a period given), is stored but does not show up in a read at a given point in time (QQL as_of, Strategy import alt)',
    '  - 取り込みが一度最後まで届いた後に、続けて取る行は、取り込んだ時刻から読める(この行まで使えないという意味ではない)': '  - Rows taken one after another after the intake has once reached its end can be read from the time they were taken in (this does not mean that those rows cannot be used)',
    '  - 公表時刻が分かるなら published_at に入れる。分からないなら、推し量って入れない(provider.md 4.8)': '  - If the publication time is known, put it in published_at. If it is not known, do not guess one (provider.md 4.8)',
    '(秘密らしい語か、渡した環境変数の値(の一部)を含むので、この行は出さない)': '(this line is not shown: it holds a word that looks like a secret, or the value (or a part) of an environment variable that was passed)',
    '…(長いので切った)': '… (cut: too long)',
    'プロバイダーの標準エラーの最後の %d 行(秘密らしい語・渡した環境変数の値(の一部)を含む行は出さない。ほかの行も、貼る前に秘密が残っていないか見てください):': "The last %d lines of the provider's standard error (lines with a word that looks like a secret, or with the value (or a part) of a passed environment variable, are not shown. Look at the other lines too for a secret left in them before you paste this anywhere):",
    'プロバイダーは標準エラーに何も書かずに終わりました(起動コマンド・パス・必要な環境変数(--env-pass)を確かめてください)': 'The provider ended without writing anything to its standard error (check the start command, the paths and the environment variables it needs (--env-pass))',
    "期間も鍵も見ない(任意の引数を無視する正しい実装)": "ignores both the period and the keys (a correct implementation that ignores the optional arguments)",
    "観測の期間が2つ未満(切り詰めて比べられない)": "fewer than two observation periods (cannot be compared after cutting)",
    "公表の時刻を未来へずらす": "shift the publication time into the future",
    "値を答えの中の最大で割る": "divide the values by the largest in the answer",
    "訂正を新しい行にせず古い行を消す": "delete the old row instead of making the correction a new row",
    "後から、前の今より前に公表した行を足す": "later, add a row published before the previous now",
    "2つの鍵をまとめた最大で割る": "divide by the largest over two keys together",
    "公表時刻を観測日の終わりで埋める": "fill the publication time with the end of the observation day",
    "# 検出力の確かめ: 見本をわざと壊して、検査器が食い違いを言うか見る": "# checking the power to detect: break the sample on purpose and see whether the checker reports the disagreement",
    "\n== 壊さない見本(鍵は1つ)": "\n== the unbroken sample (one key)",
    "ページが %d を超えても終わりません": "the pages do not end even beyond %d",
    "(%s, %s, 公表 %s)": "(%s, %s, published %s)",
    " ほか": " and more",
    "今を進める入口が無い(--now-env と --now を2つ以上)か、--live-wait が無い": "there is no way to advance the now (two or more of --now-env and --now) or no --live-wait",
    "cursor を返さないプロバイダー(期間の道だけ)": "a provider that returns no cursor (only the period path)",
    "公表時刻つきの行が3行未満(推し量りの疑いを見られない)": "fewer than three rows with a publication time (cannot look for a guess)",
    "\n結果: %s": "\nresult: %s",
    "系列プロバイダーの出力に未来の情報が混ざっていないかを外から検査する": "check from outside that the output of a series provider does not mix in information from the future",
    "プロバイダーの起動コマンド(1つの文字列。空白を含むパスは引用符で)": "the command to start the provider (one string; quote a path with spaces)",
    "検査する dataset の id(無ければ、宣言の最初の series)": "the id of the dataset to check (if omitted, the first series of the declaration)",
    "取得元の今を決める環境変数の名前(見本は STORY_NOW)": "the name of the environment variable that sets the source's now (the sample uses STORY_NOW)",
    "取得元の今(UTC の RFC 3339。時刻の順に2つ以上)": "the source's now (UTC RFC 3339; two or more, in time order)",
    "実時計の検査で、2回目を読むまで待つ秒数(C4・C5b を見る)": "in the real-clock check, seconds to wait before the second read (to see C4 and C5b)",
    "provider.json の path。env_pass の変数だけを検査の相手に渡す": "the path of provider.json; only the variables of env_pass are passed to the provider being checked",
    "プロバイダーに渡す環境変数の名前(値は表示しない)": "the name of an environment variable to pass to the provider (its value is not shown)",
    "data.read を呼ぶ回数の上限(超えたら止める)": "the upper limit of calls to data.read (it stops beyond it)",
    "data.read の呼び出しの間隔(秒)": "the interval between calls to data.read (seconds)",
    "呼ぶ回数だけを出して終わる(プロバイダーは spec だけ呼ぶ)": "print only the number of calls and finish (the provider is asked only for spec)",
    "未検査があれば失敗(終了コード 1)にする": "make it a failure (exit code 1) if anything is untested",
    "見本をわざと壊して、検査器の検出力を確かめる": "break the sample on purpose and check the power of the checker to detect",
    "--now-env には --now(2つ以上が望ましい)が要ります": "--now-env needs --now (two or more are better)",
    "# 検査の相手: %s": "# checked provider: %s",
    "# プロバイダーに渡す環境変数(名前だけ): %s": "# environment variables passed to the provider (names only): %s",
    "検査できる series の dataset が宣言にありません": "the declaration has no series dataset that can be checked",
    "# dataset %s(期間の種類 %s)。今の数 %d。data.read を呼ぶのは、少なくとも %d 回、多くて %d 回ほど(上限 --max-calls %d、間隔 --interval %s 秒)": "# dataset %s (period kind %s). Number of nows: %d. data.read is called at least %d times and about %d at most (upper limit --max-calls %d, interval --interval %s seconds)",
    "--dry-run: 呼ばずに終わります": "--dry-run: finishing without calling",
    "\n# data.read を呼んだ回数: %d": "\n# number of calls to data.read: %d",
    "結果: 全部合格(%d 件、未検査なし)。ここで見た性質の範囲です。先読みが無いことの証明ではありません": "result: all passed (%d, nothing untested). This is within the properties seen here. It is not a proof that there is no look-ahead",
    "合格  ": "PASS    ",
    "失敗  ": "FAIL    ",
    "未検査": "UNTESTED",
    "注意  ": "NOTE    ",
    "  読んだ: %s  行数 %d": "  read: %s  rows %d",
    "公表時刻が取得元の今(または呼び出しの時点)より後の行、または読めない時刻 %d 行: %s": "rows whose publication time is later than the source's now (or the moment of the call), or whose time cannot be read: %d rows: %s",
    "どの行の公表時刻も、取得元の今より後ではない(%d 時点・のべ %d 行)": "no row has a publication time later than the source's now (%d nows, %d rows in total)",
    "period_from・period_to を見ていない(頼んだ期間の外の行も返す。4.8 では任意の引数なので失敗ではない)": "does not look at period_from or period_to (it also returns rows outside the requested period. They are optional arguments in 4.8, so this is not a failure)",
    "鍵が1つだけ(絞って比べられない)": "only one key (cannot compare after narrowing)",
    "壊さない(鍵を2つにしただけ)": "not broken (only two keys)",
    "期待どおり(失敗にせず、C2・C3 は未検査)": "as expected (not a failure; C2 and C3 are untested)",
    "期待と違う(誤検出、または見逃し)": "not as expected (a false alarm or a miss)",
    "期待どおり": "as expected",
    "期待と違う": "not as expected",
    "全部期待どおり(検査器は壊した見本を見逃さない)": "all as expected (the checker does not miss a broken sample)",
    "期待と違う所があります": "something is not as expected",
    "--self-test は同じ場所の見本(provider.py)でだけ動きます": "--self-test works only with the sample (provider.py) in the same place",
    "--now は 2026-03-05T00:00:00Z の形(UTC)です": "--now is of the form 2026-03-05T00:00:00Z (UTC)",
    "--now は時刻の順に並べてください": "put --now in time order",
    "同じ場所の見本 provider.py": "the sample provider.py in the same place",
    "結果: 失敗 %d 件(合格 %d・未検査 %d)。落ちた性質は上の「失敗」の行": "result: %d failed (%d passed, %d untested). The properties that failed are in the FAIL lines above",
    "結果: 失敗なし。ただし未検査 %d 件(理由は上の「未検査」の行)。合格 %d 件だけでは「未来の情報を見ていない」とは言えません(失敗ではありません)": "result: no failure. But untested: %d (the reason is in the UNTESTED lines above). %d passes alone do not mean it does not see the future (this is not a failure)",
    "呼ぶ回数の上限 %d に達したので止めました(--max-calls で変えられる)": "stopped because the upper limit of calls, %d, was reached (change it with --max-calls)",
    "プロバイダーが答えずに終わりました(%s)": "the provider ended without answering (%s)",
    "今=%s": "now=%s",
    "期間で頼めない(%s)": "cannot ask by period (%s)",
    "観測の期間の形が読めない(%s)": "the form of the observation period cannot be read (%s)",
    "entities を見ていない(頼んでいない鍵の行も返す。4.8 では任意の引数なので失敗ではない)": "does not look at entities (it also returns rows of keys that were not asked for. They are optional arguments in 4.8, so this is not a failure)",
    "今を %d 回進めても、前に見えた行は消えず変わらず、新しい行の公表は前の今より後": "after advancing the now %d times, a row that was seen before did not disappear or change, and a new row is published after the previous now",
    "期間の道が cursor の道の部分(最新の値も同じ)": "the period path is a part of the cursor path (the latest value is the same too)",
    "全部の行で、公表時刻が観測の期間の始めから同じ差(%s)で、取得元の公表の時刻をそのまま持つとは考えにくい": "in every row the publication time has the same difference (%s) from the start of the observation period, so it is hard to think it carries the source's own publication time",
    "観測の期間が始まる前に公表したことになっている行が %d 行": "%d rows are said to have been published before their observation period starts",
    "(provider.md 4.8: 公表時刻が分からない行は入れない。疑いで、失敗にはしない。取得元が「毎日この時刻に公表する」と文書で約束しているなら問題ありません)": "(provider.md 4.8: do not put in a row whose publication time is unknown. This is a suspicion and not a failure. There is no problem if the source promises in a document that it publishes at this time every day)",
    "推し量りの疑いは見つからない(公表時刻つき %d 行)": "no suspicion of a guess was found (%d rows with a publication time)",
    "期待と違う(検査器が見逃した、または誤検出)": "not as expected (the checker missed it, or a false alarm)",
    "provider.json を読めません": "cannot read provider.json",
    "指定のプロバイダー(%d 語のコマンド)": "the given provider (a command of %d words)",
    "(起動しようとした物: %s。引用符・パスを確かめてください)": "(what was about to be started: %s. Check the quotes and the path)",
    "プロバイダーを起動できません: %s": "cannot start the provider: %s",
    "止めました: %s": "stopped: %s",
    "プロバイダーが断りました(%s)": "the provider refused (%s)",
    "期間で頼むと断られた(%s)": "it was refused when asked by period (%s)",
    "%s から %s で、前に見えた行が消えた・変わった %d 行: %s": "from %s to %s, %d rows that were seen before disappeared or changed: %s",
    "%s で新しく現れた行のうち、公表時刻が前の今 %s 以前のもの %d 行(遡って足された): %s": "at %s, rows that newly appeared with a publication time not later than the previous now %s: %d rows (added retroactively): %s",
    "期間で頼むと出るが cursor では取れない行 %d 行: %s": "%d rows come out when asked by period but cannot be taken with the cursor: %s",
    "同じ観測の最新の値が cursor の道と期間の道で違う %d 件: %s": "%d cases where the latest value of the same observation differs between the cursor path and the period path: %s",
    "cursor の続き %d 回が、その間に増えた行だけ": "the %d continuations of the cursor are only the rows that increased in the meantime",
    "比べる相手が無い(期間の道も、今を進める入口も無い)": "there is nothing to compare with (neither the period path nor a way to advance the now)",
    "推し量りの疑い: ": "suspicion of a guess: ",
    "実時計 %s": "real clock %s",
    "期間の終わりを %s にすると、全期間で頼んだ答えの同じ範囲と %d 行違う: %s": "with the end of the period at %s, %d rows differ from the same range of the answer asked for the whole period: %s",
    "期間の始めを %s にすると、全期間で頼んだ答えの同じ範囲と %d 行違う: %s": "with the start of the period at %s, %d rows differ from the same range of the answer asked for the whole period: %s",
    "期間の始め・終わりを %d か所で切っても、同じ観測の行は変わらない(のべ %d 行を比べた)": "even when the start and the end of the period are cut at %d places, the rows of the same observation do not change (%d rows were compared in total)",
    "鍵を絞って頼むと断られた(%s)": "it was refused when asked with narrowed keys (%s)",
    "前の cursor を次の今で使うと断られた(%s)": "the previous cursor was refused when used at the next now (%s)",
    "%s の cursor で %s から頼むと、その間に増えた行と %d 行違う: %s": "asking from %s with the cursor of %s, %d rows differ from the rows that increased in the meantime: %s",
    "、": ", ",
    "鍵を %s だけに絞ると、全部の鍵で頼んだ答えの同じ鍵と %d 行違う: %s": "with the keys narrowed to %s only, %d rows differ from the same keys of the answer asked for all keys: %s",
    "鍵を1つずつに絞っても(%d 鍵)、同じ鍵の行は変わらない": "even when narrowed to one key at a time (%d keys), the rows of the same key do not change",
    "出力の言語(既定は ja)": "output language (the default is ja)",
    "%s が UTC の RFC 3339 の時刻(YYYY-MM-DDTHH:MM:SSZ)ではない": "%s is not a UTC RFC 3339 time (YYYY-MM-DDTHH:MM:SSZ)",
    "%s が10進の文字列ではない": "%s is not a decimal string",
    "%s が整数の文字列ではない": "%s is not an integer string",
    "%s が文字列ではない": "%s is not a string",
    "%s が日付(YYYY-MM-DD)ではない": "%s is not a date (YYYY-MM-DD)",
    "%s が真偽値ではない": "%s is not a boolean",
    "%s の type は decimal・integer・string・boolean のどれか(float・number・x- の型は QuantsDig が取り込まない)": "the type of %s is one of decimal, integer, string, boolean (QuantsDig does not take in float, number or x- types)",
    "QuantsDig は series 以外の形をまだ取り込まない": "QuantsDig does not take in a shape other than series yet",
    "access が GRANTED ではない": "access is not GRANTED",
    "complete が偽なのに next_cursor がない": "complete is false but there is no next_cursor",
    "complete が真偽値ではない": "complete is not a boolean",
    "dataset の id %r は英小文字・数字・「.」「_」だけで、「.」で始まらず終わらない": "the dataset id %r is only lowercase letters, digits, \".\" and \"_\", and does not start or end with \".\"",
    "entity.kind は instrument・fx_pair・currency・market・custom のどれか(それ以外の種類は、仕様 3.4 のとおり QuantsDig が使わない)": "entity.kind is one of instrument, fx_pair, currency, market, custom (any other kind is not used by QuantsDig, as spec 3.4 says)",
    "fields が空(name と type が文字列でない項目は、QuantsDig は数えない)": "fields is empty (an item whose name and type are not both strings is not counted by QuantsDig)",
    "fields の name %r が重なっている": "the fields name %r appears twice",
    "fields の name %r は QuantsDig が付ける列の名前(entity・usable_from・period・period_end・published_at・fetched_at・batch)と同じ": "the fields name %r is the same as a column QuantsDig adds itself (entity, usable_from, period, period_end, published_at, fetched_at, batch)",
    "fields の name %r は英小文字・数字・「_」だけ": "the fields name %r is only lowercase letters, digits and \"_\"",
    "next_cursor が文字列ではない(空・4096バイト超も不可)": "next_cursor is not a string (empty or over 4096 bytes is not allowed either)",
    "period_end が period より前": "period_end is before period",
    "publication.availability は next_day か instant": "publication.availability is next_day or instant",
    "published_at が UTC の RFC 3339 の時刻ではない": "published_at is not a UTC RFC 3339 time",
    "schema_version は 1 以上": "schema_version is 1 or more",
    "プロバイダー名 %r は、QuantsDig が自分で読む取得元(jquants・jpx・boj・ecb・cftc・bis)の名前と同じ": "the provider name %r is the same as a source QuantsDig reads itself (jquants, jpx, boj, ecb, cftc, bis)",
    "プロバイダー名 %r は英小文字・数字・「-」「_」だけ": "the provider name %r is only lowercase letters, digits, \"-\" and \"_\"",
    "宣言していない欄 %s を行が書いている": "a row states the field %s, which is not declared",
    "答えに rows の配列がない": "the answer has no rows array",
    "行に fields(オブジェクト)がない": "a row has no fields (an object)",
    "行に period がない": "a row has no period",
    "行の entity は、空でない文字列で200バイト以下": "the entity of a row is a non-empty string of 200 bytes or less",
    "頼んだ期間(period_from 以上・period_to 未満)の外の period の行がある": "there is a row whose period is outside the period asked (period_from or later, before period_to)",
    "QuantsDig はこの dataset を使わない(%s): %s": "QuantsDig does not use this dataset (%s): %s",
    "period.kind は date か time": "period.kind is date or time",
    "QuantsDig が断る答えがある(%d 回。その答えを含む取り込みの1まとまり(最大20回の data.read)の行は、1行も取り込まれない。502 PROVIDER_BAD_ANSWER): %s": "there are answers QuantsDig refuses (%d times; not one row of the batch of an intake that holds such an answer, up to 20 data.read calls, is taken in; 502 PROVIDER_BAD_ANSWER): %s",
    "宣言は QuantsDig が使う形で、読んだ答え(%d 時点)の形も QuantsDig が受け入れる": "the declaration is in a form QuantsDig uses, and the form of the answers read (%d points in time) is accepted by QuantsDig",
    "期間・鍵を絞って頼んだ答えにも、QuantsDig が断る物がある(%d 回): %s": "some answers asked for with a period or keys are also refused by QuantsDig (%d times): %s",
    "期間を頼んだ答えに、頼んだ期間の外の行を返した回がある(%d 回)。期間を付けない取り込みは通るが、QuantsDig が期間を指定して読む時(手での読み直し、cursor のないプロバイダーの続き)は、その答えを含む取り込みの1まとまり(最大20回の data.read)の行を1行も取り込まず断る": "some answers to a request with a period returned rows outside the period asked (%d times). An intake with no period passes, but when QuantsDig reads with a period (a reading again by hand, or the continuation of a provider with no cursor) it refuses the answer and takes in not one row of the batch that holds it (up to 20 data.read calls)",
    "terms.storable は %s と読まれ、QuantsDig はこの dataset の取り込みを断る(409 TERMS_NOT_STORABLE)。取り込ませるには YES か CONDITIONAL と宣言する(宣言は、読んだ規約の事実で決める)": "terms.storable is read as %s, and QuantsDig refuses to take in this dataset (409 TERMS_NOT_STORABLE). To have it taken in, declare YES or CONDITIONAL (decide the declaration from what the terms you read say)",
}

# The usage text (the module docstring of pit_check.py).
EN_DOC = "A checker that confirms from outside that the output of a series provider \"does not mix in information from the future\". Standard library only.\n\nstory_check.py was a small copy of how QuantsDig reads (data.md 4.23), which compares the rules of the reader with a table.\nThis checker, on the other hand, checks **the rows the provider returns**, with standard input and output only (the promises of provider.md 4.8). It needs no\nQuantsDig, Rust or real data. It looks only at the following properties, which do not depend on how the rows are read.\n\n  C1 publication time <= the source's now   no row is said to have been published after the moment of that call\n  C2 cutting the period does not change values   asking with a different `period_from`/`period_to` gives the same rows for the same observation (it catches dividing by the maximum over the whole period, back-filling and so on)\n  C3 narrowing the keys does not change values   after narrowing `entities`, the rows of the remaining keys are the same (it catches standardisation or ranking across keys)\n  C4 advancing the now does not change the past  rows seen before do not disappear or change, and the publication time of a newly appeared row is later than the previous now (it catches silent rewriting and retroactive additions)\n  C5 the cursor path and the period path agree   the continuation of a cursor is only \"rows published after that\". The rows asked by period are a part of the rows the cursor can take\n  C6 suspicion of a guess (not pass or fail)  the publication time has a constant difference from the observation day, or is before the observation period starts (a suspicion that a guessed time was put in)\n\nA property that cannot be confirmed because there is no way in is not marked as passed; it is shown as \"UNTESTED\" (with the reason). \"All passed\" and \"something untested\"\ndiffer in the closing line and in the exit code.\n\nUsage (from outside the repository):\n    python3 pit_check.py                       # checks the provider.py in the same place (the sample) with the times of the story\n    python3 pit_check.py --self-test           # breaks the sample on purpose and sees that the checker always reports a disagreement\n    python3 pit_check.py --dry-run ...         # prints only the number of calls and calls nothing\n    python3 pit_check.py --provider \"python3 /path/to/provider.py\" \\\n        --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z \\\n        --provider-json /path/to/provider.json\n    python3 pit_check.py --lang en             # print in English (the default is Japanese; the same lines and the same exit code)\n\n  --now-env is the name of the environment variable that sets the source's \"now\" (the README of provider-series, \"the way in that sets the source's 'now'\").\n  Without it, this is the real-clock check (only C1, C2, C3 and C5a. C4 and C5b only when --live-wait seconds is given, with two reads apart in time).\n\nExit codes: 0 = all passed (nothing untested), 2 = no failure but something untested (not a failure, but it cannot be said that there is no look-ahead),\n            1 = a failure (or something untested with --strict), 3 = the check could not start (a start-up or argument error).\n\nThe output does not show the values of the rows (`fields`). It shows only the name of the check, the number of rows, the key (entity), the observation period (period), times and\nthe properties that failed. It does not show the values of environment variables either (names only).\n"

_HOLE = re.compile(r"%[-0-9.]*[sdrf]")


def translator():
    """A function that turns a Japanese message of pit_check.py into English: a message written as it is in the source
    (with its %-holes) by lookup, and one already filled in by matching the holes. What is not in the catalog is
    returned as it is."""
    templates = []
    for ja, en in EN.items():
        if _HOLE.search(ja):
            parts = _HOLE.split(ja)
            pattern = "^" + "(.*?)".join(re.escape(part) for part in parts) + "$"
            templates.append((sum(len(part) for part in parts), re.compile(pattern, re.S), _HOLE.sub("%s", en)))
    templates.sort(key=lambda item: -item[0])

    def tr(text):
        text = str(text)
        if text in EN:
            return EN[text]
        for _, pattern, en in templates:
            found = pattern.match(text)
            if found:
                return en % found.groups()
        return text

    return tr
