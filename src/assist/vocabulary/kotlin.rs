//! Kotlin の語。標準ライブラリと、よく使う Java の型（書き方は `Package`・`Statics`）。
//!
//! 最上位の関数は、レシーバーなしで呼べるものだけを置く（`let`・`map` などの拡張関数は、`.` の後に
//! 書くので出さない）。`run{` と書くのは、ラムダのほかに要る引数のない形を、ふだん使うもの
//! （`repeat(3) { }` や、初めの値も渡す `generateSequence` は `(`）。Java の型の静的な
//! メンバーは `java.rs` のものを使う。

use super::{Package, Statics};

pub const KEYWORDS: &str = "abstract actual annotation as break by catch class companion const \
    constructor continue crossinline data do else enum expect external false final finally for fun \
    get if import in infix init inline inner interface internal is lateinit noinline null object \
    open operator out override package private protected public reified return sealed set super \
    suspend tailrec this throw true try typealias val var vararg when where while";

/// 書かなくても使えるパッケージ。
pub const IMPLICIT: &[&str] = &[
    "kotlin",
    "kotlin.annotation",
    "kotlin.collections",
    "kotlin.comparisons",
    "kotlin.io",
    "kotlin.ranges",
    "kotlin.sequences",
    "kotlin.text",
    "java.lang",
    "kotlin.jvm",
];

pub const PACKAGES: &[Package] = &[
    Package {
        name: "kotlin",
        types: "Annotation Any ArithmeticException Array AssertionError AutoCloseable Boolean \
            BooleanArray Byte ByteArray Char CharArray CharSequence ClassCastException Comparable \
            Comparator ConcurrentModificationException Deprecated DeprecationLevel Double \
            DoubleArray DslMarker Enum Error Exception Float FloatArray Function \
            IllegalArgumentException IllegalStateException IndexOutOfBoundsException Int IntArray \
            KotlinVersion Lazy LazyThreadSafetyMode Long LongArray NoSuchElementException Nothing \
            NullPointerException Number NumberFormatException OptIn Pair PublishedApi ReplaceWith \
            RequiresOptIn Result RuntimeException Short ShortArray String Suppress Throwable Triple \
            UByte UByteArray UInt UIntArray ULong ULongArray UShort UShortArray Unit \
            UnsupportedOperationException",
        members: "TODO( arrayOf( arrayOfNulls( booleanArrayOf( byteArrayOf( charArrayOf( check( \
            checkNotNull( doubleArrayOf( emptyArray() error( floatArrayOf( intArrayOf( lazy{ \
            lazyOf( longArrayOf( repeat( require( requireNotNull( run{ runCatching{ shortArrayOf( \
            with(",
    },
    Package {
        name: "kotlin.annotation",
        types: "AnnotationRetention AnnotationTarget MustBeDocumented Repeatable Retention Target",
        members: "",
    },
    Package {
        name: "kotlin.collections",
        types: "AbstractList AbstractMap ArrayDeque ArrayList Collection Grouping HashMap HashSet \
            IndexedValue Iterable Iterator LinkedHashMap LinkedHashSet List ListIterator Map \
            MutableCollection MutableIterable MutableIterator MutableList MutableMap MutableSet \
            RandomAccess Set",
        members: "arrayListOf( buildList{ buildMap{ buildSet{ emptyList() emptyMap() emptySet() \
            hashMapOf( hashSetOf( linkedMapOf( linkedSetOf( listOf( listOfNotNull( mapOf( \
            mutableListOf( mutableMapOf( mutableSetOf( setOf( setOfNotNull(",
    },
    Package {
        name: "kotlin.comparisons",
        types: "",
        members: "compareBy{ compareByDescending{ compareValues( compareValuesBy( maxOf( minOf( \
            naturalOrder() nullsFirst( nullsLast( reverseOrder()",
    },
    Package {
        name: "kotlin.concurrent",
        types: "",
        members: "fixedRateTimer( thread{ timer(",
    },
    Package {
        name: "kotlin.io",
        types: "FileTreeWalk FileWalkDirection",
        members: "print( println( readLine() readln() readlnOrNull()",
    },
    Package {
        name: "kotlin.io.path",
        types: "",
        members: "Path( createTempDirectory( createTempFile(",
    },
    Package {
        name: "kotlin.jvm",
        types: "JvmDefaultWithCompatibility JvmField JvmInline JvmName JvmOverloads JvmRecord \
            JvmStatic JvmSuppressWildcards JvmSynthetic JvmWildcard Synchronized Throws \
            Transient Volatile",
        members: "",
    },
    Package {
        name: "kotlin.math",
        types: "",
        members: "E PI abs( acos( asin( atan( atan2( cbrt( ceil( cos( cosh( exp( floor( hypot( ln( \
            log( log10( log2( max( min( round( sign( sin( sinh( sqrt( tan( tanh( truncate(",
    },
    Package {
        name: "kotlin.properties",
        types: "Delegates ObservableProperty ReadOnlyProperty ReadWriteProperty",
        members: "",
    },
    Package {
        name: "kotlin.random",
        types: "Random",
        members: "",
    },
    Package {
        name: "kotlin.ranges",
        types: "CharRange ClosedRange IntProgression IntRange LongRange OpenEndRange",
        members: "",
    },
    Package {
        name: "kotlin.reflect",
        types: "KClass KFunction KMutableProperty KProperty KProperty0 KProperty1 KType",
        members: "typeOf()",
    },
    Package {
        name: "kotlin.sequences",
        types: "Sequence SequenceScope",
        members: "emptySequence() generateSequence( sequence{ sequenceOf(",
    },
    Package {
        name: "kotlin.system",
        types: "",
        members: "exitProcess( measureNanoTime{ measureTimeMillis{",
    },
    Package {
        name: "kotlin.text",
        types: "Appendable CharCategory Charsets MatchGroup MatchResult Regex RegexOption \
            StringBuilder Typography",
        members: "buildString{",
    },
    Package {
        name: "kotlin.time",
        types: "Duration DurationUnit TimeMark TimeSource TimedValue",
        members: "measureTime{ measureTimedValue{",
    },
    Package {
        name: "java.io",
        types: "BufferedInputStream BufferedOutputStream BufferedReader BufferedWriter \
            ByteArrayInputStream ByteArrayOutputStream Closeable DataInputStream DataOutputStream \
            EOFException File FileInputStream FileNotFoundException FileOutputStream FileReader \
            FileWriter IOException InputStream InputStreamReader ObjectInputStream \
            ObjectOutputStream OutputStream OutputStreamWriter PrintStream PrintWriter Reader \
            Serializable StringReader StringWriter UncheckedIOException Writer",
        members: "",
    },
    Package {
        name: "java.lang",
        types: "Class ClassNotFoundException InterruptedException Math Process ProcessBuilder \
            Runnable Runtime SecurityException StackTraceElement System Thread ThreadLocal",
        members: "",
    },
    Package {
        name: "java.math",
        types: "BigDecimal BigInteger MathContext RoundingMode",
        members: "",
    },
    Package {
        name: "java.net",
        types: "HttpURLConnection InetAddress InetSocketAddress MalformedURLException ServerSocket \
            Socket SocketException SocketTimeoutException URI URISyntaxException URL URLConnection \
            URLDecoder URLEncoder UnknownHostException",
        members: "",
    },
    Package {
        name: "java.net.http",
        types: "HttpClient HttpRequest HttpResponse",
        members: "",
    },
    Package {
        name: "java.nio",
        types: "ByteBuffer ByteOrder",
        members: "",
    },
    Package {
        name: "java.nio.charset",
        types: "Charset StandardCharsets",
        members: "",
    },
    Package {
        name: "java.nio.file",
        types: "FileSystem FileSystems Files NoSuchFileException Path Paths StandardCopyOption \
            StandardOpenOption",
        members: "",
    },
    Package {
        name: "java.security",
        types: "MessageDigest NoSuchAlgorithmException SecureRandom",
        members: "",
    },
    Package {
        name: "java.text",
        types: "DecimalFormat NumberFormat ParseException SimpleDateFormat",
        members: "",
    },
    Package {
        name: "java.time",
        types: "Clock DayOfWeek Instant LocalDate LocalDateTime LocalTime Month MonthDay \
            OffsetDateTime Period Year YearMonth ZoneId ZoneOffset ZonedDateTime",
        members: "",
    },
    Package {
        name: "java.time.format",
        types: "DateTimeFormatter DateTimeParseException FormatStyle",
        members: "",
    },
    Package {
        name: "java.time.temporal",
        types: "ChronoField ChronoUnit TemporalAdjusters",
        members: "",
    },
    Package {
        name: "java.util",
        types: "Base64 Calendar Collections Currency Date EnumMap EnumSet LinkedList Locale Objects \
            Optional PriorityQueue Properties Scanner TimeZone Timer TimerTask TreeMap TreeSet \
            UUID",
        members: "",
    },
    Package {
        name: "java.util.concurrent",
        types: "Callable CancellationException CompletableFuture ConcurrentHashMap \
            ConcurrentLinkedQueue CopyOnWriteArrayList CountDownLatch ExecutionException Executor \
            ExecutorService Executors Future LinkedBlockingQueue ScheduledExecutorService Semaphore \
            ThreadLocalRandom TimeUnit TimeoutException",
        members: "",
    },
    Package {
        name: "java.util.concurrent.atomic",
        types: "AtomicBoolean AtomicInteger AtomicLong AtomicReference",
        members: "",
    },
    Package {
        name: "java.util.concurrent.locks",
        types: "ReentrantLock ReentrantReadWriteLock",
        members: "",
    },
];

pub const STATICS: &[Statics] = &[
    Statics {
        type_name: "AnnotationRetention",
        members: "BINARY RUNTIME SOURCE",
    },
    Statics {
        type_name: "AnnotationTarget",
        members: "ANNOTATION_CLASS CLASS CONSTRUCTOR EXPRESSION FIELD FILE FUNCTION LOCAL_VARIABLE \
            PROPERTY PROPERTY_GETTER PROPERTY_SETTER TYPE TYPEALIAS TYPE_PARAMETER VALUE_PARAMETER",
    },
    Statics {
        type_name: "Byte",
        members: "MAX_VALUE MIN_VALUE SIZE_BITS SIZE_BYTES",
    },
    Statics {
        type_name: "Char",
        members: "MAX_VALUE MIN_VALUE",
    },
    Statics {
        type_name: "Charsets",
        members: "ISO_8859_1 US_ASCII UTF_16 UTF_16BE UTF_16LE UTF_32 UTF_8",
    },
    Statics {
        type_name: "Delegates",
        members: "notNull() observable( vetoable(",
    },
    Statics {
        type_name: "DeprecationLevel",
        members: "ERROR HIDDEN WARNING",
    },
    Statics {
        type_name: "Double",
        members: "MAX_VALUE MIN_VALUE NEGATIVE_INFINITY NaN POSITIVE_INFINITY",
    },
    Statics {
        type_name: "Duration",
        members: "INFINITE ZERO parse( parseIsoString( parseOrNull(",
    },
    Statics {
        type_name: "DurationUnit",
        members: "DAYS HOURS MICROSECONDS MILLISECONDS MINUTES NANOSECONDS SECONDS",
    },
    Statics {
        type_name: "Float",
        members: "MAX_VALUE MIN_VALUE NEGATIVE_INFINITY NaN POSITIVE_INFINITY",
    },
    Statics {
        type_name: "Int",
        members: "MAX_VALUE MIN_VALUE SIZE_BITS SIZE_BYTES",
    },
    Statics {
        type_name: "IntRange",
        members: "EMPTY",
    },
    Statics {
        type_name: "KotlinVersion",
        members: "CURRENT",
    },
    Statics {
        type_name: "LazyThreadSafetyMode",
        members: "NONE PUBLICATION SYNCHRONIZED",
    },
    Statics {
        type_name: "Long",
        members: "MAX_VALUE MIN_VALUE SIZE_BITS SIZE_BYTES",
    },
    Statics {
        type_name: "Map",
        members: "*Entry",
    },
    Statics {
        type_name: "MutableMap",
        members: "*MutableEntry",
    },
    Statics {
        type_name: "Random",
        members: "nextBoolean() nextBytes( nextDouble() nextFloat() nextInt( nextLong(",
    },
    Statics {
        type_name: "Regex",
        members: "escape( escapeReplacement( fromLiteral(",
    },
    Statics {
        type_name: "RegexOption",
        members: "COMMENTS DOT_MATCHES_ALL IGNORE_CASE LITERAL MULTILINE",
    },
    Statics {
        type_name: "Result",
        members: "failure( success(",
    },
    Statics {
        type_name: "Short",
        members: "MAX_VALUE MIN_VALUE",
    },
    Statics {
        type_name: "String",
        members: "CASE_INSENSITIVE_ORDER format(",
    },
    Statics {
        type_name: "TimeSource",
        members: "*Monotonic",
    },
    Statics {
        type_name: "UInt",
        members: "MAX_VALUE MIN_VALUE",
    },
    Statics {
        type_name: "ULong",
        members: "MAX_VALUE MIN_VALUE",
    },
];
