//! Instant zero-I/O offline EN<->ZH and technical dictionary lookup.

/// Offline dictionary entry returned by [`lookup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictionaryEntry {
    pub word: &'static str,
    pub phonetic: &'static str,
    pub part_of_speech: &'static str,
    pub definition: &'static str,
}

const ENTRIES: &[DictionaryEntry] = &[
    DictionaryEntry {
        word: "abstract",
        phonetic: "/ˈæbstrækt/",
        part_of_speech: "adj./v.",
        definition: "抽象的；摘要；提取 (existing in thought or as an idea)",
    },
    DictionaryEntry {
        word: "access",
        phonetic: "/ˈækses/",
        part_of_speech: "n./v.",
        definition: "访问；权限；存取 (obtain or retrieve data)",
    },
    DictionaryEntry {
        word: "accumulate",
        phonetic: "/əˈkjuːmjəleɪt/",
        part_of_speech: "v.",
        definition: "累积；积聚 (gather together over time)",
    },
    DictionaryEntry {
        word: "accurate",
        phonetic: "/ˈækjərət/",
        part_of_speech: "adj.",
        definition: "精确的；准确的 (correct in all details)",
    },
    DictionaryEntry {
        word: "acquire",
        phonetic: "/əˈkwaɪər/",
        part_of_speech: "v.",
        definition: "获取；取得（锁或资源）(obtain a lock or resource)",
    },
    DictionaryEntry {
        word: "adjacent",
        phonetic: "/əˈdʒeɪsənt/",
        part_of_speech: "adj.",
        definition: "相邻的；邻近的 (next to or adjoining)",
    },
    DictionaryEntry {
        word: "aggregate",
        phonetic: "/ˈæɡrɪɡət/",
        part_of_speech: "v./n.",
        definition: "聚合；汇总 (combine into a whole)",
    },
    DictionaryEntry {
        word: "algorithm",
        phonetic: "/ˈælɡərɪðəm/",
        part_of_speech: "n.",
        definition: "算法 (step-by-step procedure for solving a problem)",
    },
    DictionaryEntry {
        word: "alias",
        phonetic: "/ˈeɪliəs/",
        part_of_speech: "n.",
        definition: "别名；快捷名称 (an alternate name or shortcut)",
    },
    DictionaryEntry {
        word: "allocate",
        phonetic: "/ˈæləkeɪt/",
        part_of_speech: "v.",
        definition: "分配（内存或资源）(reserve memory or resources)",
    },
    DictionaryEntry {
        word: "ambiguous",
        phonetic: "/æmˈbɪɡjuəs/",
        part_of_speech: "adj.",
        definition: "歧义的；含糊的 (open to more than one interpretation)",
    },
    DictionaryEntry {
        word: "anchor",
        phonetic: "/ˈæŋkər/",
        part_of_speech: "n./v.",
        definition: "锚点；固定 (fasten securely to a reference)",
    },
    DictionaryEntry {
        word: "annotate",
        phonetic: "/ˈænəteɪt/",
        part_of_speech: "v.",
        definition: "注解；标注 (add explanatory notes or metadata)",
    },
    DictionaryEntry {
        word: "anonymous",
        phonetic: "/əˈnɒnɪməs/",
        part_of_speech: "adj.",
        definition: "匿名的；无名的 (without an explicit identifier)",
    },
    DictionaryEntry {
        word: "api",
        phonetic: "/ˌeɪpiːˈaɪ/",
        part_of_speech: "n.",
        definition: "应用程序编程接口 (Application Programming Interface)",
    },
    DictionaryEntry {
        word: "append",
        phonetic: "/əˈpend/",
        part_of_speech: "v.",
        definition: "追加；附加到末尾 (add to the end of a file or list)",
    },
    DictionaryEntry {
        word: "arbitrary",
        phonetic: "/ˈɑːrbɪtreri/",
        part_of_speech: "adj.",
        definition: "任意的；武断的 (based on random choice rather than rule)",
    },
    DictionaryEntry {
        word: "archive",
        phonetic: "/ˈɑːrkaɪv/",
        part_of_speech: "n./v.",
        definition: "归档；压缩包 (long-term collection or compressed bundle)",
    },
    DictionaryEntry {
        word: "artifact",
        phonetic: "/ˈɑːrtɪfækt/",
        part_of_speech: "n.",
        definition: "构建产物；工件 (output produced during build or analysis)",
    },
    DictionaryEntry {
        word: "assert",
        phonetic: "/əˈsɜːrt/",
        part_of_speech: "v.",
        definition: "断言；声明 (verify an expected runtime condition)",
    },
    DictionaryEntry {
        word: "async",
        phonetic: "/ˈeɪsɪŋk/",
        part_of_speech: "adj.",
        definition: "异步的；非阻塞并发的 (non-blocking concurrent execution)",
    },
    DictionaryEntry {
        word: "atomic",
        phonetic: "/əˈtɒmɪk/",
        part_of_speech: "adj.",
        definition: "原子的；不可分割的 (indivisible all-or-nothing operation)",
    },
    DictionaryEntry {
        word: "attribute",
        phonetic: "/ˈætrɪbjuːt/",
        part_of_speech: "n.",
        definition: "属性；特征标记 (metadata property attached to an item)",
    },
    DictionaryEntry {
        word: "audit",
        phonetic: "/ˈɔːdɪt/",
        part_of_speech: "n./v.",
        definition: "审计；检查 (systematic inspection for correctness or security)",
    },
    DictionaryEntry {
        word: "authentication",
        phonetic: "/ɔːˌθentɪˈkeɪʃn/",
        part_of_speech: "n.",
        definition: "身份认证 (verifying identity via credentials or keys)",
    },
    DictionaryEntry {
        word: "authorization",
        phonetic: "/ˌɔːθəraɪˈzeɪʃn/",
        part_of_speech: "n.",
        definition: "授权；权限检查 (granting permission to perform an action)",
    },
    DictionaryEntry {
        word: "bandwidth",
        phonetic: "/ˈbændwɪdθ/",
        part_of_speech: "n.",
        definition: "带宽；传输容量 (maximum data transfer rate)",
    },
    DictionaryEntry {
        word: "benchmark",
        phonetic: "/ˈbentʃmɑːrk/",
        part_of_speech: "n./v.",
        definition: "基准测试；性能评测 (standard point of reference for performance)",
    },
    DictionaryEntry {
        word: "binary",
        phonetic: "/ˈbaɪnəri/",
        part_of_speech: "adj./n.",
        definition: "二进制；可执行文件 (base-2 encoding or compiled executable)",
    },
    DictionaryEntry {
        word: "boolean",
        phonetic: "/ˈbuːliən/",
        part_of_speech: "adj./n.",
        definition: "布尔值；真假类型 (logical true or false value)",
    },
    DictionaryEntry {
        word: "boundary",
        phonetic: "/ˈbaʊndri/",
        part_of_speech: "n.",
        definition: "边界；界限 (dividing limit or trust perimeter)",
    },
    DictionaryEntry {
        word: "branch",
        phonetic: "/bræntʃ/",
        part_of_speech: "n./v.",
        definition: "分支；条件跳转 (divergent line of code or version history)",
    },
    DictionaryEntry {
        word: "buffer",
        phonetic: "/ˈbʌfər/",
        part_of_speech: "n./v.",
        definition: "缓冲区；暂存 (temporary memory region for data transfer)",
    },
    DictionaryEntry {
        word: "bundle",
        phonetic: "/ˈbʌndl/",
        part_of_speech: "n.",
        definition: "安装包；资源束 (packaged directory or distribution unit)",
    },
    DictionaryEntry {
        word: "cache",
        phonetic: "/kæʃ/",
        part_of_speech: "n./v.",
        definition: "缓存；高速暂存 (fast storage layer holding recent results)",
    },
    DictionaryEntry {
        word: "callback",
        phonetic: "/ˈkɔːlbæk/",
        part_of_speech: "n.",
        definition: "回调函数 (function passed as argument to run later)",
    },
    DictionaryEntry {
        word: "canonical",
        phonetic: "/kəˈnɒnɪkl/",
        part_of_speech: "adj.",
        definition: "规范的；标准化的 (reduced to a single standard form)",
    },
    DictionaryEntry {
        word: "capacity",
        phonetic: "/kəˈpæsəti/",
        part_of_speech: "n.",
        definition: "容量；最大承载量 (maximum amount a container can hold)",
    },
    DictionaryEntry {
        word: "capture",
        phonetic: "/ˈkæptʃər/",
        part_of_speech: "v./n.",
        definition: "捕获；抓取 (record state, input, or screen selection)",
    },
    DictionaryEntry {
        word: "cascade",
        phonetic: "/kæˈskeɪd/",
        part_of_speech: "v./n.",
        definition: "级联；层叠传递 (propagate sequentially through layers)",
    },
    DictionaryEntry {
        word: "catalog",
        phonetic: "/ˈkætəlɒɡ/",
        part_of_speech: "n.",
        definition: "目录；索引清单 (structured list of indexed items)",
    },
    DictionaryEntry {
        word: "certificate",
        phonetic: "/sərˈtɪfɪkət/",
        part_of_speech: "n.",
        definition: "数字证书 (cryptographic identity document for TLS)",
    },
    DictionaryEntry {
        word: "channel",
        phonetic: "/ˈtʃænl/",
        part_of_speech: "n.",
        definition: "通道；信道 (typed conduit for message passing)",
    },
    DictionaryEntry {
        word: "checkpoint",
        phonetic: "/ˈtʃekpɔɪnt/",
        part_of_speech: "n.",
        definition: "检查点；恢复点 (saved progress marker for recovery)",
    },
    DictionaryEntry {
        word: "chunk",
        phonetic: "/tʃʌŋk/",
        part_of_speech: "n.",
        definition: "数据块；分片 (contiguous block of bytes or text)",
    },
    DictionaryEntry {
        word: "cipher",
        phonetic: "/ˈsaɪfər/",
        part_of_speech: "n.",
        definition: "密码算法；密文 (algorithm for encryption and decryption)",
    },
    DictionaryEntry {
        word: "clamp",
        phonetic: "/klæmp/",
        part_of_speech: "v.",
        definition: "钳位；限制范围 (constrain a value within min and max)",
    },
    DictionaryEntry {
        word: "closure",
        phonetic: "/ˈkloʊʒər/",
        part_of_speech: "n.",
        definition: "闭包 (function capturing variables from enclosing scope)",
    },
    DictionaryEntry {
        word: "cluster",
        phonetic: "/ˈklʌstər/",
        part_of_speech: "n.",
        definition: "集群；簇 (group of linked nodes working together)",
    },
    DictionaryEntry {
        word: "coalesce",
        phonetic: "/ˌkoʊəˈles/",
        part_of_speech: "v.",
        definition: "合并；聚并 (combine multiple adjacent updates into one)",
    },
    DictionaryEntry {
        word: "codec",
        phonetic: "/ˈkoʊdek/",
        part_of_speech: "n.",
        definition: "编解码器 (coder-decoder for media or data streams)",
    },
    DictionaryEntry {
        word: "commit",
        phonetic: "/kəˈmɪt/",
        part_of_speech: "v./n.",
        definition: "提交；持久化事务 (record changes permanently)",
    },
    DictionaryEntry {
        word: "compact",
        phonetic: "/kəmˈpækt/",
        part_of_speech: "adj./v.",
        definition: "紧凑的；压缩整理 (concise or reclaim fragmented space)",
    },
    DictionaryEntry {
        word: "compiler",
        phonetic: "/kəmˈpaɪlər/",
        part_of_speech: "n.",
        definition: "编译器 (program translating source code to machine code)",
    },
    DictionaryEntry {
        word: "compress",
        phonetic: "/kəmˈpres/",
        part_of_speech: "v.",
        definition: "压缩 (reduce data size using encoding)",
    },
    DictionaryEntry {
        word: "concurrency",
        phonetic: "/kənˈkɜːrənsi/",
        part_of_speech: "n.",
        definition: "并发 (managing multiple overlapping computations)",
    },
    DictionaryEntry {
        word: "config",
        phonetic: "/kənˈfɪɡ/",
        part_of_speech: "n.",
        definition: "配置；设定 (settings controlling program behavior)",
    },
    DictionaryEntry {
        word: "conflict",
        phonetic: "/ˈkɒnflɪkt/",
        part_of_speech: "n.",
        definition: "冲突；竞争 (incompatible edits, shortcuts, or locks)",
    },
    DictionaryEntry {
        word: "consensus",
        phonetic: "/kənˈsensəs/",
        part_of_speech: "n.",
        definition: "共识；一致协议 (agreement among distributed nodes)",
    },
    DictionaryEntry {
        word: "console",
        phonetic: "/ˈkɒnsoʊl/",
        part_of_speech: "n.",
        definition: "控制台；终端 (text interface for system interaction)",
    },
    DictionaryEntry {
        word: "constant",
        phonetic: "/ˈkɒnstənt/",
        part_of_speech: "n./adj.",
        definition: "常量；恒定的 (value fixed at compile or init time)",
    },
    DictionaryEntry {
        word: "container",
        phonetic: "/kənˈteɪnər/",
        part_of_speech: "n.",
        definition: "容器 (isolated runtime package or data structure)",
    },
    DictionaryEntry {
        word: "context",
        phonetic: "/ˈkɒntekst/",
        part_of_speech: "n.",
        definition: "上下文；语境 (surrounding state or execution environment)",
    },
    DictionaryEntry {
        word: "contiguous",
        phonetic: "/kənˈtɪɡjuəs/",
        part_of_speech: "adj.",
        definition: "连续的；邻接的 (sharing a common border without gaps)",
    },
    DictionaryEntry {
        word: "contract",
        phonetic: "/ˈkɒntrækt/",
        part_of_speech: "n.",
        definition: "契约；接口协议 (formal specification between modules)",
    },
    DictionaryEntry {
        word: "converge",
        phonetic: "/kənˈvɜːrdʒ/",
        part_of_speech: "v.",
        definition: "收敛；汇聚 (come together toward a unified state)",
    },
    DictionaryEntry {
        word: "coroutine",
        phonetic: "/ˈkoʊruːtiːn/",
        part_of_speech: "n.",
        definition: "协程 (suspendable lightweight execution routine)",
    },
    DictionaryEntry {
        word: "credential",
        phonetic: "/krəˈdenʃl/",
        part_of_speech: "n.",
        definition: "凭据；密钥令牌 (secret proving identity or access)",
    },
    DictionaryEntry {
        word: "cursor",
        phonetic: "/ˈkɜːrsər/",
        part_of_speech: "n.",
        definition: "光标；游标 (pointer position in UI or database scan)",
    },
    DictionaryEntry {
        word: "daemon",
        phonetic: "/ˈdiːmən/",
        part_of_speech: "n.",
        definition: "守护进程；后台服务 (long-running background process)",
    },
    DictionaryEntry {
        word: "deadlock",
        phonetic: "/ˈdedlɒk/",
        part_of_speech: "n.",
        definition: "死锁 (circular wait where threads block each other)",
    },
    DictionaryEntry {
        word: "debounce",
        phonetic: "/diːˈbaʊns/",
        part_of_speech: "v.",
        definition: "防抖 (delay action until rapid input pauses)",
    },
    DictionaryEntry {
        word: "debug",
        phonetic: "/diːˈbʌɡ/",
        part_of_speech: "v.",
        definition: "调试；排错 (identify and remove defects from code)",
    },
    DictionaryEntry {
        word: "decode",
        phonetic: "/diːˈkoʊd/",
        part_of_speech: "v.",
        definition: "解码；解析 (convert encoded bytes back to original form)",
    },
    DictionaryEntry {
        word: "decrypt",
        phonetic: "/diːˈkrɪpt/",
        part_of_speech: "v.",
        definition: "解密 (restore ciphertext into plaintext)",
    },
    DictionaryEntry {
        word: "deduplicate",
        phonetic: "/diːˈdjuːplɪkeɪt/",
        part_of_speech: "v.",
        definition: "去重；消除重复 (remove duplicate records or chunks)",
    },
    DictionaryEntry {
        word: "default",
        phonetic: "/dɪˈfɔːlt/",
        part_of_speech: "n./adj.",
        definition: "默认；预设值 (preselected fallback option)",
    },
    DictionaryEntry {
        word: "defer",
        phonetic: "/dɪˈfɜːr/",
        part_of_speech: "v.",
        definition: "推迟；延迟执行 (postpone execution until scope exit)",
    },
    DictionaryEntry {
        word: "delegate",
        phonetic: "/ˈdelɪɡeɪt/",
        part_of_speech: "v./n.",
        definition: "委托；代理 (assign responsibility to another handler)",
    },
    DictionaryEntry {
        word: "delta",
        phonetic: "/ˈdeltə/",
        part_of_speech: "n.",
        definition: "增量；差异 (incremental change between two states)",
    },
    DictionaryEntry {
        word: "dependency",
        phonetic: "/dɪˈpendənsi/",
        part_of_speech: "n.",
        definition: "依赖项 (external package or prerequisite module)",
    },
    DictionaryEntry {
        word: "deploy",
        phonetic: "/dɪˈplɔɪ/",
        part_of_speech: "v.",
        definition: "部署；发布 (install and run software in target environment)",
    },
    DictionaryEntry {
        word: "deprecated",
        phonetic: "/ˈdeprəkeɪtɪd/",
        part_of_speech: "adj.",
        definition: "已弃用的 (marked obsolete and scheduled for removal)",
    },
    DictionaryEntry {
        word: "derive",
        phonetic: "/dɪˈraɪv/",
        part_of_speech: "v.",
        definition: "派生；推导 (obtain or generate from a base rule)",
    },
    DictionaryEntry {
        word: "deserialize",
        phonetic: "/diːˈsɪriəlaɪz/",
        part_of_speech: "v.",
        definition: "反序列化 (reconstruct objects from wire/disk bytes)",
    },
    DictionaryEntry {
        word: "deterministic",
        phonetic: "/dɪˌtɜːrmɪˈnɪstɪk/",
        part_of_speech: "adj.",
        definition: "确定性的 (always yields same output for same input)",
    },
    DictionaryEntry {
        word: "diagnose",
        phonetic: "/ˈdaɪəɡnoʊz/",
        part_of_speech: "v.",
        definition: "诊断；排查 (determine root cause of an issue)",
    },
    DictionaryEntry {
        word: "diff",
        phonetic: "/dɪf/",
        part_of_speech: "n./v.",
        definition: "差异对比 (comparison showing lines added or removed)",
    },
    DictionaryEntry {
        word: "digest",
        phonetic: "/ˈdaɪdʒest/",
        part_of_speech: "n.",
        definition: "摘要；哈希值 (fixed-length cryptographic hash output)",
    },
    DictionaryEntry {
        word: "directory",
        phonetic: "/dəˈrektəri/",
        part_of_speech: "n.",
        definition: "目录；文件夹 (filesystem container holding entries)",
    },
    DictionaryEntry {
        word: "dispatch",
        phonetic: "/dɪˈspætʃ/",
        part_of_speech: "v./n.",
        definition: "分发；调度 (route an event or task to its handler)",
    },
    DictionaryEntry {
        word: "distributed",
        phonetic: "/dɪˈstrɪbjuːtɪd/",
        part_of_speech: "adj.",
        definition: "分布式的 (spread across multiple networked machines)",
    },
    DictionaryEntry {
        word: "domain",
        phonetic: "/doʊˈmeɪn/",
        part_of_speech: "n.",
        definition: "域名；领域 (network hostname or problem sphere)",
    },
    DictionaryEntry {
        word: "dpi",
        phonetic: "/ˌdiːpiːˈaɪ/",
        part_of_speech: "n.",
        definition: "每英寸点数；显示缩放密度 (dots per inch display scale)",
    },
    DictionaryEntry {
        word: "drain",
        phonetic: "/dreɪn/",
        part_of_speech: "v.",
        definition: "排空；耗尽读取 (consume all remaining buffered items)",
    },
    DictionaryEntry {
        word: "dynamic",
        phonetic: "/daɪˈnæmɪk/",
        part_of_speech: "adj.",
        definition: "动态的 (determined or updated at runtime)",
    },
    DictionaryEntry {
        word: "eager",
        phonetic: "/ˈiːɡər/",
        part_of_speech: "adj.",
        definition: "急切的；预先加载的 (evaluating immediately rather than lazily)",
    },
    DictionaryEntry {
        word: "elevated",
        phonetic: "/ˈelɪveɪtɪd/",
        part_of_speech: "adj.",
        definition: "提权的；管理员权限的 (running with higher OS privileges)",
    },
    DictionaryEntry {
        word: "embed",
        phonetic: "/ɪmˈbed/",
        part_of_speech: "v.",
        definition: "嵌入；内嵌 (enclose an asset or vector representation)",
    },
    DictionaryEntry {
        word: "embedding",
        phonetic: "/ɪmˈbedɪŋ/",
        part_of_speech: "n.",
        definition: "向量嵌入 (dense numeric vector representing semantics)",
    },
    DictionaryEntry {
        word: "emit",
        phonetic: "/ɪˈmɪt/",
        part_of_speech: "v.",
        definition: "发出；触发事件 (produce and send an event or signal)",
    },
    DictionaryEntry {
        word: "encode",
        phonetic: "/ɪnˈkoʊd/",
        part_of_speech: "v.",
        definition: "编码 (convert data into a specified representation)",
    },
    DictionaryEntry {
        word: "encrypt",
        phonetic: "/ɪnˈkrɪpt/",
        part_of_speech: "v.",
        definition: "加密 (scramble plaintext so only authorized keys read it)",
    },
    DictionaryEntry {
        word: "endpoint",
        phonetic: "/ˈendpɔɪnt/",
        part_of_speech: "n.",
        definition: "端点；接口地址 (network URL where an API listens)",
    },
    DictionaryEntry {
        word: "entropy",
        phonetic: "/ˈentrəpi/",
        part_of_speech: "n.",
        definition: "熵；随机度 (measure of randomness or uncertainty)",
    },
    DictionaryEntry {
        word: "enum",
        phonetic: "/ˈiːnʌm/",
        part_of_speech: "n.",
        definition: "枚举类型 (tagged union or fixed set of variants)",
    },
    DictionaryEntry {
        word: "ephemeral",
        phonetic: "/ɪˈfemərəl/",
        part_of_speech: "adj.",
        definition: "短暂的；临时的 (lasting for a very short time)",
    },
    DictionaryEntry {
        word: "escape",
        phonetic: "/ɪˈskeɪp/",
        part_of_speech: "v./n.",
        definition: "转义；退出键 (quote special characters safely)",
    },
    DictionaryEntry {
        word: "evaluate",
        phonetic: "/ɪˈvæljueɪt/",
        part_of_speech: "v.",
        definition: "求值；评估 (compute the value of an expression)",
    },
    DictionaryEntry {
        word: "evict",
        phonetic: "/ɪˈvɪkt/",
        part_of_speech: "v.",
        definition: "逐出；淘汰缓存 (remove an item from a bounded cache)",
    },
    DictionaryEntry {
        word: "exception",
        phonetic: "/ɪkˈsepʃn/",
        part_of_speech: "n.",
        definition: "异常；例外情况 (unexpected error interrupting control flow)",
    },
    DictionaryEntry {
        word: "execute",
        phonetic: "/ˈeksɪkjuːt/",
        part_of_speech: "v.",
        definition: "执行；运行 (carry out a command or instruction)",
    },
    DictionaryEntry {
        word: "explicit",
        phonetic: "/ɪkˈsplɪsɪt/",
        part_of_speech: "adj.",
        definition: "显式的；明确的 (stated clearly without implicit inference)",
    },
    DictionaryEntry {
        word: "fallback",
        phonetic: "/ˈfɔːlbæk/",
        part_of_speech: "n.",
        definition: "回退；兜底方案 (backup option used when primary fails)",
    },
    DictionaryEntry {
        word: "fetch",
        phonetic: "/fetʃ/",
        part_of_speech: "v.",
        definition: "拉取；获取 (retrieve data from network or store)",
    },
    DictionaryEntry {
        word: "ffi",
        phonetic: "/ˌef.efˈaɪ/",
        part_of_speech: "n.",
        definition: "外部函数接口 (Foreign Function Interface between languages)",
    },
    DictionaryEntry {
        word: "filter",
        phonetic: "/ˈfɪltər/",
        part_of_speech: "n./v.",
        definition: "过滤器；筛选 (select matching items from a stream)",
    },
    DictionaryEntry {
        word: "finite",
        phonetic: "/ˈfaɪnaɪt/",
        part_of_speech: "adj.",
        definition: "有限的；非无穷的 (bounded and not NaN or infinite)",
    },
    DictionaryEntry {
        word: "firmware",
        phonetic: "/ˈfɜːrmwer/",
        part_of_speech: "n.",
        definition: "固件 (low-level software embedded in hardware)",
    },
    DictionaryEntry {
        word: "flush",
        phonetic: "/flʌʃ/",
        part_of_speech: "v.",
        definition: "刷新；落盘清空 (write buffered data out immediately)",
    },
    DictionaryEntry {
        word: "format",
        phonetic: "/ˈfɔːrmæt/",
        part_of_speech: "n./v.",
        definition: "格式；格式化 (arranged structure of data or text)",
    },
    DictionaryEntry {
        word: "fragment",
        phonetic: "/ˈfræɡmənt/",
        part_of_speech: "n.",
        definition: "片段；URL 锚段 (small detached part or URI hash section)",
    },
    DictionaryEntry {
        word: "framework",
        phonetic: "/ˈfreɪmwɜːrk/",
        part_of_speech: "n.",
        definition: "框架 (reusable platform structure for applications)",
    },
    DictionaryEntry {
        word: "gateway",
        phonetic: "/ˈɡeɪtweɪ/",
        part_of_speech: "n.",
        definition: "网关 (network node bridging separate protocols or subnets)",
    },
    DictionaryEntry {
        word: "generic",
        phonetic: "/dʒəˈnerɪk/",
        part_of_speech: "adj.",
        definition: "泛型的；通用的 (parameterized over types)",
    },
    DictionaryEntry {
        word: "gradient",
        phonetic: "/ˈɡreɪdiənt/",
        part_of_speech: "n.",
        definition: "梯度；渐变 (rate of change or smooth color transition)",
    },
    DictionaryEntry {
        word: "hash",
        phonetic: "/hæʃ/",
        part_of_speech: "n./v.",
        definition: "哈希；散列 (map arbitrary data to fixed-size digest)",
    },
    DictionaryEntry {
        word: "heap",
        phonetic: "/hiːp/",
        part_of_speech: "n.",
        definition: "堆内存；堆结构 (dynamic allocation pool or priority tree)",
    },
    DictionaryEntry {
        word: "heuristic",
        phonetic: "/hjʊˈrɪstɪk/",
        part_of_speech: "n./adj.",
        definition: "启发式方法 (practical approximation rule for speed)",
    },
    DictionaryEntry {
        word: "hotkey",
        phonetic: "/ˈhɒtkiː/",
        part_of_speech: "n.",
        definition: "全局快捷键；热键 (keyboard shortcut registered system-wide)",
    },
    DictionaryEntry {
        word: "http",
        phonetic: "/ˌeɪtʃtiːtiːˈpiː/",
        part_of_speech: "n.",
        definition: "超文本传输协议 (Hypertext Transfer Protocol)",
    },
    DictionaryEntry {
        word: "hydrate",
        phonetic: "/ˈhaɪdreɪt/",
        part_of_speech: "v.",
        definition: "水合；下载云端占位文件 (materialize cloud placeholder bytes locally)",
    },
    DictionaryEntry {
        word: "idempotent",
        phonetic: "/ˌaɪdemˈpoʊtənt/",
        part_of_speech: "adj.",
        definition: "幂等的 (repeating operation produces identical state)",
    },
    DictionaryEntry {
        word: "immutable",
        phonetic: "/ɪˈmjuːtəbl/",
        part_of_speech: "adj.",
        definition: "不可变的 (unchangeable after creation)",
    },
    DictionaryEntry {
        word: "index",
        phonetic: "/ˈɪndeks/",
        part_of_speech: "n./v.",
        definition: "索引；建立索引 (fast lookup structure over records)",
    },
    DictionaryEntry {
        word: "inference",
        phonetic: "/ˈɪnfərəns/",
        part_of_speech: "n.",
        definition: "推理；模型推断 (running a trained model on new input)",
    },
    DictionaryEntry {
        word: "inline",
        phonetic: "/ˈɪnlaɪn/",
        part_of_speech: "adj.",
        definition: "内联的；行内的 (embedded directly in place)",
    },
    DictionaryEntry {
        word: "instance",
        phonetic: "/ˈɪnstəns/",
        part_of_speech: "n.",
        definition: "实例 (concrete realization of a class or process)",
    },
    DictionaryEntry {
        word: "interface",
        phonetic: "/ˈɪntərfeɪs/",
        part_of_speech: "n.",
        definition: "接口；界面 (shared boundary across components or UI)",
    },
    DictionaryEntry {
        word: "interrupt",
        phonetic: "/ˌɪntəˈrʌpt/",
        part_of_speech: "n./v.",
        definition: "中断 (signal pausing execution to handle urgent event)",
    },
    DictionaryEntry {
        word: "invariant",
        phonetic: "/ɪnˈveriənt/",
        part_of_speech: "n.",
        definition: "不变量 (condition that must always remain true)",
    },
    DictionaryEntry {
        word: "iterator",
        phonetic: "/ˈɪtəreɪtər/",
        part_of_speech: "n.",
        definition: "迭代器 (object yielding items sequentially)",
    },
    DictionaryEntry {
        word: "json",
        phonetic: "/ˈdʒeɪsən/",
        part_of_speech: "n.",
        definition: "JSON 数据格式 (JavaScript Object Notation)",
    },
    DictionaryEntry {
        word: "kernel",
        phonetic: "/ˈkɜːrnl/",
        part_of_speech: "n.",
        definition: "内核 (core privileged layer of an operating system)",
    },
    DictionaryEntry {
        word: "lambda",
        phonetic: "/ˈlæmdə/",
        part_of_speech: "n.",
        definition: "匿名函数 (inline function expression)",
    },
    DictionaryEntry {
        word: "latency",
        phonetic: "/ˈleɪtənsi/",
        part_of_speech: "n.",
        definition: "延迟；响应时延 (time interval between request and response)",
    },
    DictionaryEntry {
        word: "lexer",
        phonetic: "/ˈleksər/",
        part_of_speech: "n.",
        definition: "词法分析器 (scanner turning characters into tokens)",
    },
    DictionaryEntry {
        word: "library",
        phonetic: "/ˈlaɪbreri/",
        part_of_speech: "n.",
        definition: "程序库；资料库 (reusable collection of code or data)",
    },
    DictionaryEntry {
        word: "lifetime",
        phonetic: "/ˈlaɪftaɪm/",
        part_of_speech: "n.",
        definition: "生命周期 (scope duration for which a reference is valid)",
    },
    DictionaryEntry {
        word: "locale",
        phonetic: "/loʊˈkæl/",
        part_of_speech: "n.",
        definition: "区域设置；语言环境 (language and regional formatting rules)",
    },
    DictionaryEntry {
        word: "lock",
        phonetic: "/lɒk/",
        part_of_speech: "n./v.",
        definition: "锁；互斥同步 (synchronization primitive guarding shared state)",
    },
    DictionaryEntry {
        word: "loopback",
        phonetic: "/ˈluːpbæk/",
        part_of_speech: "n.",
        definition: "本地回环地址 (127.0.0.1 / ::1 local-only network interface)",
    },
    DictionaryEntry {
        word: "manifest",
        phonetic: "/ˈmænɪfest/",
        part_of_speech: "n.",
        definition: "清单文件 (metadata file describing package contents)",
    },
    DictionaryEntry {
        word: "marshal",
        phonetic: "/ˈmɑːrʃl/",
        part_of_speech: "v.",
        definition: "编组；跨边界序列化 (pack data for ABI or RPC transfer)",
    },
    DictionaryEntry {
        word: "memory",
        phonetic: "/ˈmeməri/",
        part_of_speech: "n.",
        definition: "内存；存储器 (volatile RAM used by running programs)",
    },
    DictionaryEntry {
        word: "metadata",
        phonetic: "/ˈmetədeɪtə/",
        part_of_speech: "n.",
        definition: "元数据 (data describing properties of other data)",
    },
    DictionaryEntry {
        word: "middleware",
        phonetic: "/ˈmɪdlwer/",
        part_of_speech: "n.",
        definition: "中间件 (software layer bridging transport and handlers)",
    },
    DictionaryEntry {
        word: "migration",
        phonetic: "/maɪˈɡreɪʃn/",
        part_of_speech: "n.",
        definition: "数据迁移；模式升级 (transitioning schema or config versions)",
    },
    DictionaryEntry {
        word: "mock",
        phonetic: "/mɒk/",
        part_of_speech: "n./v.",
        definition: "模拟对象 (test double replacing a real dependency)",
    },
    DictionaryEntry {
        word: "mutex",
        phonetic: "/ˈmjuːteks/",
        part_of_speech: "n.",
        definition: "互斥锁 (mutual exclusion lock across threads)",
    },
    DictionaryEntry {
        word: "namespace",
        phonetic: "/ˈneɪmspeɪs/",
        part_of_speech: "n.",
        definition: "命名空间 (logical container disambiguating symbol names)",
    },
    DictionaryEntry {
        word: "nonce",
        phonetic: "/nɒns/",
        part_of_speech: "n.",
        definition: "一次性随机数；CSP 令牌 (number used once for security)",
    },
    DictionaryEntry {
        word: "normalize",
        phonetic: "/ˈnɔːrməlaɪz/",
        part_of_speech: "v.",
        definition: "归一化；规范化 (convert into canonical standard form)",
    },
    DictionaryEntry {
        word: "null",
        phonetic: "/nʌl/",
        part_of_speech: "n./adj.",
        definition: "空值；零指针 (absent value or zero byte)",
    },
    DictionaryEntry {
        word: "offset",
        phonetic: "/ˈɔːfset/",
        part_of_speech: "n.",
        definition: "偏移量 (byte or element distance from a base)",
    },
    DictionaryEntry {
        word: "opaque",
        phonetic: "/oʊˈpeɪk/",
        part_of_speech: "adj.",
        definition: "不透明的；封装隐藏的 (hiding internal representation)",
    },
    DictionaryEntry {
        word: "optimize",
        phonetic: "/ˈɒptɪmaɪz/",
        part_of_speech: "v.",
        definition: "优化 (improve speed, memory, or efficiency)",
    },
    DictionaryEntry {
        word: "overflow",
        phonetic: "/ˌoʊvərˈfloʊ/",
        part_of_speech: "n./v.",
        definition: "溢出 (exceeding numeric or buffer capacity)",
    },
    DictionaryEntry {
        word: "overlay",
        phonetic: "/ˈoʊvərleɪ/",
        part_of_speech: "n.",
        definition: "浮层；叠加视图 (UI layer displayed above main content)",
    },
    DictionaryEntry {
        word: "packet",
        phonetic: "/ˈpækɪt/",
        part_of_speech: "n.",
        definition: "数据包 (formatted unit of network transmission)",
    },
    DictionaryEntry {
        word: "parallel",
        phonetic: "/ˈpærəlel/",
        part_of_speech: "adj.",
        definition: "并行的 (executing simultaneously on multiple cores)",
    },
    DictionaryEntry {
        word: "parser",
        phonetic: "/ˈpɑːrsər/",
        part_of_speech: "n.",
        definition: "解析器 (component converting raw text into structured AST)",
    },
    DictionaryEntry {
        word: "payload",
        phonetic: "/ˈpeɪloʊd/",
        part_of_speech: "n.",
        definition: "有效载荷；数据体 (actual message data inside envelope)",
    },
    DictionaryEntry {
        word: "permission",
        phonetic: "/pərˈmɪʃn/",
        part_of_speech: "n.",
        definition: "权限；许可 (access right granted by the OS)",
    },
    DictionaryEntry {
        word: "persist",
        phonetic: "/pərˈsɪst/",
        part_of_speech: "v.",
        definition: "持久化 (save state safely to non-volatile storage)",
    },
    DictionaryEntry {
        word: "pipeline",
        phonetic: "/ˈpaɪplaɪn/",
        part_of_speech: "n.",
        definition: "流水线；管道 (chained stages transforming inputs)",
    },
    DictionaryEntry {
        word: "placeholder",
        phonetic: "/ˈpleɪshoʊldər/",
        part_of_speech: "n.",
        definition: "占位符；云端未下载文件 (stub representing deferred data)",
    },
    DictionaryEntry {
        word: "pointer",
        phonetic: "/ˈpɔɪntər/",
        part_of_speech: "n.",
        definition: "指针 (variable holding a memory address)",
    },
    DictionaryEntry {
        word: "polling",
        phonetic: "/ˈpoʊlɪŋ/",
        part_of_speech: "n.",
        definition: "轮询 (repeatedly checking state at intervals)",
    },
    DictionaryEntry {
        word: "port",
        phonetic: "/pɔːrt/",
        part_of_speech: "n./v.",
        definition: "端口；移植 (network endpoint number or platform adaptation)",
    },
    DictionaryEntry {
        word: "predicate",
        phonetic: "/ˈpredɪkət/",
        part_of_speech: "n.",
        definition: "谓词；条件函数 (function returning true or false)",
    },
    DictionaryEntry {
        word: "prefix",
        phonetic: "/ˈpriːfɪks/",
        part_of_speech: "n.",
        definition: "前缀 (leading substring or path root)",
    },
    DictionaryEntry {
        word: "process",
        phonetic: "/ˈprɑːses/",
        part_of_speech: "n.",
        definition: "进程 (isolated running program with own address space)",
    },
    DictionaryEntry {
        word: "protocol",
        phonetic: "/ˈproʊtəkɒl/",
        part_of_speech: "n.",
        definition: "协议；通信规范 (rules governing data exchange)",
    },
    DictionaryEntry {
        word: "proxy",
        phonetic: "/ˈprɒksi/",
        part_of_speech: "n.",
        definition: "代理服务器 (intermediary forwarding network requests)",
    },
    DictionaryEntry {
        word: "query",
        phonetic: "/ˈkwɪri/",
        part_of_speech: "n./v.",
        definition: "查询；检索 (search request against an index or database)",
    },
    DictionaryEntry {
        word: "queue",
        phonetic: "/kjuː/",
        part_of_speech: "n.",
        definition: "队列 (first-in first-out ordered collection)",
    },
    DictionaryEntry {
        word: "recursion",
        phonetic: "/rɪˈkɜːrʒn/",
        part_of_speech: "n.",
        definition: "递归 (function invoking itself on smaller inputs)",
    },
    DictionaryEntry {
        word: "redirect",
        phonetic: "/ˌriːdəˈrekt/",
        part_of_speech: "v./n.",
        definition: "重定向 (forward request to another URL or stream)",
    },
    DictionaryEntry {
        word: "refactor",
        phonetic: "/riːˈfæktər/",
        part_of_speech: "v.",
        definition: "重构 (restructure internal code without changing behavior)",
    },
    DictionaryEntry {
        word: "regex",
        phonetic: "/ˈredʒeks/",
        part_of_speech: "n.",
        definition: "正则表达式 (regular expression pattern matcher)",
    },
    DictionaryEntry {
        word: "registry",
        phonetic: "/ˈredʒɪstri/",
        part_of_speech: "n.",
        definition: "注册表；注册中心 (central configuration or lookup store)",
    },
    DictionaryEntry {
        word: "regression",
        phonetic: "/rɪˈɡreʃn/",
        part_of_speech: "n.",
        definition: "回归缺陷 (reappearance of a previously fixed bug)",
    },
    DictionaryEntry {
        word: "render",
        phonetic: "/ˈrendər/",
        part_of_speech: "v.",
        definition: "渲染；绘制 (generate visual UI or HTML from data)",
    },
    DictionaryEntry {
        word: "reparse",
        phonetic: "/riːˈpɑːrs/",
        part_of_speech: "v./n.",
        definition: "重解析点 (Win32 NTFS symlink/cloud filter tag)",
    },
    DictionaryEntry {
        word: "repository",
        phonetic: "/rɪˈpɒzətɔːri/",
        part_of_speech: "n.",
        definition: "代码仓库；存储库 (versioned storage of files and history)",
    },
    DictionaryEntry {
        word: "resolve",
        phonetic: "/rɪˈzɒlv/",
        part_of_speech: "v.",
        definition: "解析；解决 (translate name to target or settle state)",
    },
    DictionaryEntry {
        word: "restore",
        phonetic: "/rɪˈstɔːr/",
        part_of_speech: "v.",
        definition: "恢复；还原 (return window or data to prior state)",
    },
    DictionaryEntry {
        word: "retry",
        phonetic: "/ˌriːˈtraɪ/",
        part_of_speech: "v.",
        definition: "重试 (attempt failed operation again)",
    },
    DictionaryEntry {
        word: "rollback",
        phonetic: "/ˈroʊlbæk/",
        part_of_speech: "n./v.",
        definition: "回滚 (revert partial transaction to prior clean state)",
    },
    DictionaryEntry {
        word: "runtime",
        phonetic: "/ˈrʌntaɪm/",
        part_of_speech: "n.",
        definition: "运行时 (execution environment while program runs)",
    },
    DictionaryEntry {
        word: "sandbox",
        phonetic: "/ˈsændbɒks/",
        part_of_speech: "n.",
        definition: "沙箱 (restricted environment isolating untrusted code)",
    },
    DictionaryEntry {
        word: "schema",
        phonetic: "/ˈskiːmə/",
        part_of_speech: "n.",
        definition: "模式；数据结构定义 (blueprint describing table or JSON shape)",
    },
    DictionaryEntry {
        word: "scope",
        phonetic: "/skoʊp/",
        part_of_speech: "n.",
        definition: "作用域；索引范围 (bounded region of visibility or paths)",
    },
    DictionaryEntry {
        word: "semaphore",
        phonetic: "/ˈseməfɔːr/",
        part_of_speech: "n.",
        definition: "信号量 (counting primitive limiting concurrent access)",
    },
    DictionaryEntry {
        word: "serialize",
        phonetic: "/ˈsɪriəlaɪz/",
        part_of_speech: "v.",
        definition: "序列化 (encode data structures into bytes or JSON)",
    },
    DictionaryEntry {
        word: "session",
        phonetic: "/ˈseʃn/",
        part_of_speech: "n.",
        definition: "会话 (stateful interaction window or connection)",
    },
    DictionaryEntry {
        word: "shell",
        phonetic: "/ʃel/",
        part_of_speech: "n.",
        definition: "外壳程序；命令行 (OS user interface or command interpreter)",
    },
    DictionaryEntry {
        word: "signature",
        phonetic: "/ˈsɪɡnətʃər/",
        part_of_speech: "n.",
        definition: "签名；函数签名 (type interface or cryptographic proof)",
    },
    DictionaryEntry {
        word: "snapshot",
        phonetic: "/ˈsnæpʃɒt/",
        part_of_speech: "n.",
        definition: "快照 (point-in-time immutable copy of state)",
    },
    DictionaryEntry {
        word: "snippet",
        phonetic: "/ˈsnɪpɪt/",
        part_of_speech: "n.",
        definition: "代码片段；常用短语 (reusable template or short excerpt)",
    },
    DictionaryEntry {
        word: "socket",
        phonetic: "/ˈsɒkɪt/",
        part_of_speech: "n.",
        definition: "套接字 (bidirectional IPC or network endpoint)",
    },
    DictionaryEntry {
        word: "stack",
        phonetic: "/stæk/",
        part_of_speech: "n.",
        definition: "栈；调用堆栈 (last-in first-out call or data frame)",
    },
    DictionaryEntry {
        word: "stream",
        phonetic: "/striːm/",
        part_of_speech: "n./v.",
        definition: "流；流式传输 (continuous sequence of incremental data)",
    },
    DictionaryEntry {
        word: "struct",
        phonetic: "/strʌkt/",
        part_of_speech: "n.",
        definition: "结构体 (composite value type grouping named fields)",
    },
    DictionaryEntry {
        word: "stub",
        phonetic: "/stʌb/",
        part_of_speech: "n.",
        definition: "桩；占位实现 (minimal placeholder module or function)",
    },
    DictionaryEntry {
        word: "symlink",
        phonetic: "/ˈsɪmlɪŋk/",
        part_of_speech: "n.",
        definition: "符号链接 (filesystem link pointing to another path)",
    },
    DictionaryEntry {
        word: "sync",
        phonetic: "/sɪŋk/",
        part_of_speech: "v./n.",
        definition: "同步 (keep state consistent across threads or replicas)",
    },
    DictionaryEntry {
        word: "syntax",
        phonetic: "/ˈsɪntæks/",
        part_of_speech: "n.",
        definition: "语法 (grammar rules defining valid language forms)",
    },
    DictionaryEntry {
        word: "telemetry",
        phonetic: "/təˈlemətri/",
        part_of_speech: "n.",
        definition: "遥测；运行指标 (automated collection of metrics or logs)",
    },
    DictionaryEntry {
        word: "thread",
        phonetic: "/θred/",
        part_of_speech: "n.",
        definition: "线程 (lightweight execution unit sharing process memory)",
    },
    DictionaryEntry {
        word: "throttle",
        phonetic: "/ˈθrɒtl/",
        part_of_speech: "v.",
        definition: "节流；限流 (cap operation frequency within rate limit)",
    },
    DictionaryEntry {
        word: "timeout",
        phonetic: "/ˈtaɪmaʊt/",
        part_of_speech: "n.",
        definition: "超时 (maximum wait duration before aborting)",
    },
    DictionaryEntry {
        word: "token",
        phonetic: "/ˈtoʊkən/",
        part_of_speech: "n.",
        definition: "令牌；词元 (auth credential, lexical unit, or LLM chunk)",
    },
    DictionaryEntry {
        word: "trace",
        phonetic: "/treɪs/",
        part_of_speech: "n./v.",
        definition: "追踪；调用链 (record of execution path across steps)",
    },
    DictionaryEntry {
        word: "transaction",
        phonetic: "/trænˈzækʃn/",
        part_of_speech: "n.",
        definition: "事务 (atomic group of database operations)",
    },
    DictionaryEntry {
        word: "transient",
        phonetic: "/ˈtrænziənt/",
        part_of_speech: "adj.",
        definition: "瞬态的；临时的 (short-lived and recoverable)",
    },
    DictionaryEntry {
        word: "transport",
        phonetic: "/ˈtrænspɔːrt/",
        part_of_speech: "n.",
        definition: "传输层 (underlying network delivery mechanism)",
    },
    DictionaryEntry {
        word: "truncate",
        phonetic: "/trʌŋˈkeɪt/",
        part_of_speech: "v.",
        definition: "截断 (shorten output or file to a fixed cap)",
    },
    DictionaryEntry {
        word: "tuple",
        phonetic: "/ˈtʌpl/",
        part_of_speech: "n.",
        definition: "元组 (fixed-size ordered heterogeneous sequence)",
    },
    DictionaryEntry {
        word: "unicode",
        phonetic: "/ˈjuːnɪkoʊd/",
        part_of_speech: "n.",
        definition: "统一码；万国码 (universal character encoding standard)",
    },
    DictionaryEntry {
        word: "upsert",
        phonetic: "/ˈʌpsɜːrt/",
        part_of_speech: "v.",
        definition: "插入或更新 (update existing row or insert if absent)",
    },
    DictionaryEntry {
        word: "utf8",
        phonetic: "/ˌjuːtiːefˈeɪt/",
        part_of_speech: "n.",
        definition: "UTF-8 编码 (variable-width 1-4 byte Unicode encoding)",
    },
    DictionaryEntry {
        word: "validate",
        phonetic: "/ˈvælɪdeɪt/",
        part_of_speech: "v.",
        definition: "校验；验证 (check input or schema conformance)",
    },
    DictionaryEntry {
        word: "vector",
        phonetic: "/ˈvektər/",
        part_of_speech: "n.",
        definition: "向量；动态数组 (growable array or embedding coordinates)",
    },
    DictionaryEntry {
        word: "verbose",
        phonetic: "/vɜːrˈboʊs/",
        part_of_speech: "adj.",
        definition: "冗长的；详细日志模式 (producing detailed diagnostic output)",
    },
    DictionaryEntry {
        word: "virtual",
        phonetic: "/ˈvɜːrtʃuəl/",
        part_of_speech: "adj.",
        definition: "虚拟的 (software-simulated rather than physical)",
    },
    DictionaryEntry {
        word: "volatile",
        phonetic: "/ˈvɒlətaɪl/",
        part_of_speech: "adj.",
        definition: "易变的；易失的 (subject to rapid change or not persisted)",
    },
    DictionaryEntry {
        word: "webhook",
        phonetic: "/ˈwebhʊk/",
        part_of_speech: "n.",
        definition: "网络钩子 (HTTP callback triggered on remote events)",
    },
    DictionaryEntry {
        word: "websocket",
        phonetic: "/ˈwebsɒkɪt/",
        part_of_speech: "n.",
        definition: "全双工网页套接字 (persistent bidirectional HTTP-upgraded channel)",
    },
    DictionaryEntry {
        word: "widget",
        phonetic: "/ˈwɪdʒɪt/",
        part_of_speech: "n.",
        definition: "微件；界面控件 (reusable interactive UI component)",
    },
    DictionaryEntry {
        word: "worker",
        phonetic: "/ˈwɜːrkər/",
        part_of_speech: "n.",
        definition: "工作线程/节点 (background executor processing queued tasks)",
    },
    DictionaryEntry {
        word: "workspace",
        phonetic: "/ˈwɜːrkspeɪs/",
        part_of_speech: "n.",
        definition: "工作区 (project directory holding coordinated crates/files)",
    },
];

/// Extracts the lookup term from explicit dictionary command prefixes (`dict `, `define `, `词典 `, etc.).
pub fn parse_dictionary_query(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    for prefix in ["dict", "define", "词典", "查词", "定义", "dingyi", "chaci"] {
        let rest = if prefix.is_ascii() {
            trimmed
                .get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|_| &trimmed[prefix.len()..])
        } else {
            trimmed.strip_prefix(prefix)
        };
        if let Some(after) = rest {
            let word = if let Some(after_colon) =
                after.strip_prefix(':').or_else(|| after.strip_prefix('：'))
            {
                after_colon.trim()
            } else if after.starts_with(char::is_whitespace) {
                after.trim()
            } else {
                continue;
            };
            if !word.is_empty() && word.len() <= 100 {
                return Some(word);
            }
            return None;
        }
    }
    None
}

/// Performs an instant 0ms lookup against the embedded EN<->ZH technical dictionary.
/// Accepts either explicit prefixes (`dict cache`, `词典 延迟`) or a bare term (`cache`).
pub fn lookup(query: &str) -> Vec<DictionaryEntry> {
    let raw_trimmed = query.trim();
    if raw_trimmed.is_empty() {
        return Vec::new();
    }

    // Explicit `dict ` / `define ` / `词典 ` with empty target must return empty.
    for prefix in ["dict", "define", "词典", "查词", "定义"] {
        if raw_trimmed.eq_ignore_ascii_case(prefix) || raw_trimmed == prefix {
            return Vec::new();
        }
    }

    let term = parse_dictionary_query(raw_trimmed).unwrap_or(raw_trimmed);
    let lower = term.to_lowercase();
    if lower.is_empty() {
        return Vec::new();
    }

    let is_cjk = term.chars().any(|c| ('\u{3400}'..='\u{9FFF}').contains(&c));

    let mut ranked: Vec<(i32, &DictionaryEntry)> = Vec::new();
    for entry in ENTRIES {
        let score = if entry.word == lower {
            100
        } else if entry.word.starts_with(&lower) {
            85
        } else if is_cjk && entry.definition.starts_with(term) {
            90
        } else if is_cjk && entry.definition.contains(term) {
            75
        } else if lower.len() >= 3 && entry.word.contains(&lower) {
            65
        } else {
            continue;
        };
        ranked.push((score, entry));
    }

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.word.cmp(b.1.word)));
    ranked
        .into_iter()
        .take(8)
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// Returns total embedded dictionary entry count.
pub fn entry_count() -> usize {
    ENTRIES.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_has_curated_entries_and_instant_en_zh_lookup() {
        assert!(
            entry_count() >= 150,
            "expected >= 150 entries, got {}",
            entry_count()
        );

        let exact = lookup("dict Latency");
        assert!(!exact.is_empty());
        assert_eq!(exact[0].word, "latency");
        assert!(exact[0].definition.contains("延迟"));

        let define_cmd = lookup("define ephemeral");
        assert_eq!(define_cmd[0].word, "ephemeral");

        let zh_cmd = lookup("词典 缓存");
        assert!(!zh_cmd.is_empty());
        assert_eq!(zh_cmd[0].word, "cache");

        let prefix = lookup("hydr");
        assert!(prefix.iter().any(|e| e.word == "hydrate"));

        assert!(lookup("dict").is_empty());
        assert!(lookup("nonexistent_xyzzy_token").is_empty());
    }
}
