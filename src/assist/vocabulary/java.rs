//! Java の語。JDK 17 にあるものに限る（書き方は `Package`・`Statics`）。

use super::{Package, Statics};

pub const KEYWORDS: &str = "abstract assert boolean break byte case catch char class continue \
    default do double else enum extends false final finally float for if implements import \
    instanceof int interface long native new null package permits private protected public record \
    return sealed short static strictfp super switch synchronized this throw throws transient true \
    try var void volatile when while yield";

/// 書かなくても使えるパッケージ。
pub const IMPLICIT: &[&str] = &["java.lang"];

pub const PACKAGES: &[Package] = &[
    Package {
        name: "java.lang",
        types: "ArithmeticException ArrayIndexOutOfBoundsException AssertionError AutoCloseable \
            Boolean Byte CharSequence Character Class ClassCastException ClassNotFoundException \
            CloneNotSupportedException Cloneable Comparable Deprecated Double Enum Error \
            Exception Float FunctionalInterface IllegalArgumentException IllegalStateException \
            IndexOutOfBoundsException Integer InterruptedException Iterable Long Math \
            NoSuchFieldException NoSuchMethodException NullPointerException Number \
            NumberFormatException Object OutOfMemoryError Override Process ProcessBuilder Record \
            ReflectiveOperationException Runnable Runtime RuntimeException SafeVarargs \
            SecurityException Short StackOverflowError StackTraceElement String StringBuffer \
            StringBuilder StringIndexOutOfBoundsException SuppressWarnings System Thread \
            ThreadLocal Throwable UnsupportedOperationException Void",
        members: "",
    },
    Package {
        name: "java.lang.annotation",
        types: "Documented ElementType Inherited Repeatable Retention RetentionPolicy Target",
        members: "",
    },
    Package {
        name: "java.lang.reflect",
        types: "Constructor Field InvocationTargetException Method Modifier Proxy",
        members: "",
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
        types: "HttpClient HttpHeaders HttpRequest HttpResponse",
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
        types: "DirectoryStream FileAlreadyExistsException FileSystem FileSystems FileVisitResult \
            Files InvalidPathException NoSuchFileException Path PathMatcher Paths \
            SimpleFileVisitor StandardCopyOption StandardOpenOption",
        members: "",
    },
    Package {
        name: "java.nio.file.attribute",
        types: "BasicFileAttributes FileTime PosixFilePermission",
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
        types: "Clock DateTimeException DayOfWeek Duration Instant LocalDate LocalDateTime \
            LocalTime Month MonthDay OffsetDateTime Period Year YearMonth ZoneId ZoneOffset \
            ZonedDateTime",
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
        types: "AbstractList AbstractMap ArrayDeque ArrayList Arrays Base64 BitSet Calendar \
            Collection Collections Comparator ConcurrentModificationException Currency Date Deque \
            EnumMap EnumSet HashMap HashSet Iterator LinkedHashMap LinkedHashSet LinkedList List \
            Locale Map NavigableMap NavigableSet NoSuchElementException Objects Optional \
            OptionalDouble OptionalInt OptionalLong PriorityQueue Properties Queue Random \
            ResourceBundle Scanner ServiceLoader Set SortedMap SortedSet StringJoiner \
            StringTokenizer TimeZone Timer TimerTask TreeMap TreeSet UUID",
        members: "",
    },
    Package {
        name: "java.util.concurrent",
        types: "ArrayBlockingQueue BlockingQueue Callable CancellationException CompletableFuture \
            CompletionException ConcurrentHashMap ConcurrentLinkedQueue ConcurrentMap \
            CopyOnWriteArrayList CountDownLatch CyclicBarrier ExecutionException Executor \
            ExecutorService Executors ForkJoinPool Future LinkedBlockingQueue \
            ScheduledExecutorService ScheduledFuture Semaphore ThreadFactory ThreadLocalRandom \
            ThreadPoolExecutor TimeUnit TimeoutException",
        members: "",
    },
    Package {
        name: "java.util.concurrent.atomic",
        types: "AtomicBoolean AtomicInteger AtomicLong AtomicReference LongAdder",
        members: "",
    },
    Package {
        name: "java.util.concurrent.locks",
        types: "Condition Lock ReadWriteLock ReentrantLock ReentrantReadWriteLock",
        members: "",
    },
    Package {
        name: "java.util.function",
        types: "BiConsumer BiFunction BiPredicate BinaryOperator BooleanSupplier Consumer \
            DoubleUnaryOperator Function IntBinaryOperator IntConsumer IntFunction IntPredicate \
            IntSupplier IntUnaryOperator LongFunction LongSupplier Predicate Supplier \
            ToDoubleFunction ToIntFunction ToLongFunction UnaryOperator",
        members: "",
    },
    Package {
        name: "java.util.regex",
        types: "MatchResult Matcher Pattern PatternSyntaxException",
        members: "",
    },
    Package {
        name: "java.util.stream",
        types: "Collector Collectors DoubleStream IntStream LongStream Stream",
        members: "",
    },
];

pub const STATICS: &[Statics] = &[
    Statics {
        type_name: "Arrays",
        members: "asList( binarySearch( copyOf( copyOfRange( deepEquals( deepToString( equals( \
            fill( hashCode( setAll( sort( stream( toString(",
    },
    Statics {
        type_name: "Base64",
        members: "getDecoder() getEncoder() getMimeDecoder() getMimeEncoder() getUrlDecoder() \
            getUrlEncoder()",
    },
    Statics {
        type_name: "BigDecimal",
        members: "ONE TEN ZERO valueOf(",
    },
    Statics {
        type_name: "BigInteger",
        members: "ONE TEN TWO ZERO valueOf(",
    },
    Statics {
        type_name: "Boolean",
        members: "FALSE TRUE compare( parseBoolean( toString( valueOf(",
    },
    Statics {
        type_name: "Character",
        members: "MAX_VALUE MIN_VALUE compare( getNumericValue( isAlphabetic( isDigit( isLetter( \
            isLetterOrDigit( isLowerCase( isUpperCase( isWhitespace( toChars( toLowerCase( \
            toString( toUpperCase( valueOf(",
    },
    Statics {
        type_name: "ChronoUnit",
        members: "DAYS HOURS MILLIS MINUTES MONTHS NANOS SECONDS WEEKS YEARS",
    },
    Statics {
        type_name: "Collections",
        members: "addAll( binarySearch( emptyList() emptyMap() emptySet() frequency( max( min( \
            nCopies( reverse( reverseOrder() shuffle( singleton( singletonList( singletonMap( sort( \
            swap( synchronizedList( synchronizedMap( unmodifiableCollection( unmodifiableList( \
            unmodifiableMap( unmodifiableSet(",
    },
    Statics {
        type_name: "Collectors",
        members: "averagingDouble( averagingInt( averagingLong( collectingAndThen( counting() \
            filtering( flatMapping( groupingBy( groupingByConcurrent( joining( mapping( maxBy( \
            minBy( partitioningBy( reducing( summarizingInt( summingDouble( summingInt( \
            summingLong( teeing( toCollection( toList() toMap( toSet() toUnmodifiableList() \
            toUnmodifiableMap( toUnmodifiableSet()",
    },
    Statics {
        type_name: "Comparator",
        members: "comparing( comparingDouble( comparingInt( comparingLong( naturalOrder() \
            nullsFirst( nullsLast( reverseOrder()",
    },
    Statics {
        type_name: "CompletableFuture",
        members: "allOf( anyOf( completedFuture( failedFuture( runAsync( supplyAsync(",
    },
    Statics {
        type_name: "DateTimeFormatter",
        members: "BASIC_ISO_DATE ISO_DATE ISO_DATE_TIME ISO_INSTANT ISO_LOCAL_DATE \
            ISO_LOCAL_DATE_TIME ISO_LOCAL_TIME ISO_OFFSET_DATE_TIME ISO_TIME ISO_ZONED_DATE_TIME \
            RFC_1123_DATE_TIME ofLocalizedDate( ofLocalizedDateTime( ofLocalizedTime( ofPattern(",
    },
    Statics {
        type_name: "DayOfWeek",
        members: "FRIDAY MONDAY SATURDAY SUNDAY THURSDAY TUESDAY WEDNESDAY from( of(",
    },
    Statics {
        type_name: "Double",
        members: "MAX_VALUE MIN_VALUE NEGATIVE_INFINITY NaN POSITIVE_INFINITY compare( isFinite( \
            isInfinite( isNaN( max( min( parseDouble( sum( toString( valueOf(",
    },
    Statics {
        type_name: "Duration",
        members: "ZERO between( of( ofDays( ofHours( ofMillis( ofMinutes( ofNanos( ofSeconds( \
            parse(",
    },
    Statics {
        type_name: "ElementType",
        members: "ANNOTATION_TYPE CONSTRUCTOR FIELD LOCAL_VARIABLE METHOD PACKAGE PARAMETER \
            RECORD_COMPONENT TYPE TYPE_PARAMETER TYPE_USE",
    },
    Statics {
        type_name: "Executors",
        members: "newCachedThreadPool() newFixedThreadPool( newScheduledThreadPool( \
            newSingleThreadExecutor() newSingleThreadScheduledExecutor() newWorkStealingPool()",
    },
    Statics {
        type_name: "Files",
        members: "copy( createDirectories( createDirectory( createFile( createTempDirectory( \
            createTempFile( delete( deleteIfExists( exists( find( getLastModifiedTime( isDirectory( \
            isReadable( isRegularFile( isSameFile( isWritable( lines( list( move( mismatch( \
            newBufferedReader( newBufferedWriter( newDirectoryStream( newInputStream( \
            newOutputStream( notExists( probeContentType( readAllBytes( readAllLines( \
            readAttributes( readString( size( walk( walkFileTree( write( writeString(",
    },
    Statics {
        type_name: "Function",
        members: "identity()",
    },
    Statics {
        type_name: "HttpClient",
        members: "newBuilder() newHttpClient()",
    },
    Statics {
        type_name: "HttpRequest",
        members: "*BodyPublishers *Builder newBuilder()",
    },
    Statics {
        type_name: "HttpResponse",
        members: "*BodyHandler *BodyHandlers",
    },
    Statics {
        type_name: "Instant",
        members: "EPOCH MAX MIN from( now() ofEpochMilli( ofEpochSecond( parse(",
    },
    Statics {
        type_name: "IntStream",
        members: "concat( empty() generate( iterate( of( range( rangeClosed(",
    },
    Statics {
        type_name: "Integer",
        members: "MAX_VALUE MIN_VALUE bitCount( compare( highestOneBit( max( min( \
            numberOfLeadingZeros( numberOfTrailingZeros( parseInt( signum( sum( toBinaryString( \
            toHexString( toString( valueOf(",
    },
    Statics {
        type_name: "List",
        members: "copyOf( of(",
    },
    Statics {
        type_name: "LocalDate",
        members: "EPOCH MAX MIN from( now() of( ofEpochDay( ofInstant( ofYearDay( parse(",
    },
    Statics {
        type_name: "LocalDateTime",
        members: "MAX MIN from( now() of( ofEpochSecond( ofInstant( parse(",
    },
    Statics {
        type_name: "LocalTime",
        members: "MAX MIDNIGHT MIN NOON from( now() of( ofInstant( ofSecondOfDay( parse(",
    },
    Statics {
        type_name: "Locale",
        members: "ENGLISH JAPAN JAPANESE KOREA KOREAN ROOT UK US forLanguageTag( \
            getAvailableLocales() getDefault() setDefault(",
    },
    Statics {
        type_name: "Long",
        members: "MAX_VALUE MIN_VALUE bitCount( compare( max( min( parseLong( signum( sum( \
            toBinaryString( toHexString( toString( valueOf(",
    },
    Statics {
        type_name: "Map",
        members: "*Entry copyOf( entry( of( ofEntries(",
    },
    Statics {
        type_name: "Math",
        members: "E PI abs( acos( addExact( asin( atan( atan2( cbrt( ceil( cos( exp( floor( \
            floorDiv( floorMod( hypot( log( log10( max( min( multiplyExact( negateExact( pow( \
            random() rint( round( signum( sin( sqrt( subtractExact( tan( toDegrees( toIntExact( \
            toRadians(",
    },
    Statics {
        type_name: "MessageDigest",
        members: "getInstance( isEqual(",
    },
    Statics {
        type_name: "Objects",
        members: "checkIndex( compare( equals( hash( hashCode( isNull( nonNull( requireNonNull( \
            requireNonNullElse( requireNonNullElseGet( toString(",
    },
    Statics {
        type_name: "Optional",
        members: "empty() of( ofNullable(",
    },
    Statics {
        type_name: "Path",
        members: "of(",
    },
    Statics {
        type_name: "Paths",
        members: "get(",
    },
    Statics {
        type_name: "Pattern",
        members: "CASE_INSENSITIVE COMMENTS DOTALL MULTILINE UNICODE_CASE compile( matches( quote(",
    },
    Statics {
        type_name: "RetentionPolicy",
        members: "CLASS RUNTIME SOURCE",
    },
    Statics {
        type_name: "RoundingMode",
        members: "CEILING DOWN FLOOR HALF_DOWN HALF_EVEN HALF_UP UNNECESSARY UP",
    },
    Statics {
        type_name: "Set",
        members: "copyOf( of(",
    },
    Statics {
        type_name: "StandardCharsets",
        members: "ISO_8859_1 US_ASCII UTF_16 UTF_16BE UTF_16LE UTF_8",
    },
    Statics {
        type_name: "StandardCopyOption",
        members: "ATOMIC_MOVE COPY_ATTRIBUTES REPLACE_EXISTING",
    },
    Statics {
        type_name: "StandardOpenOption",
        members: "APPEND CREATE CREATE_NEW READ TRUNCATE_EXISTING WRITE",
    },
    Statics {
        type_name: "Stream",
        members: "builder() concat( empty() generate( iterate( of( ofNullable(",
    },
    Statics {
        type_name: "String",
        members: "CASE_INSENSITIVE_ORDER copyValueOf( format( join( valueOf(",
    },
    Statics {
        type_name: "System",
        members: "arraycopy( currentTimeMillis() err exit( getProperty( getenv( identityHashCode( \
            in lineSeparator() nanoTime() out setProperty(",
    },
    Statics {
        type_name: "Thread",
        members: "currentThread() interrupted() onSpinWait() sleep( yield()",
    },
    Statics {
        type_name: "ThreadLocalRandom",
        members: "current()",
    },
    Statics {
        type_name: "TimeUnit",
        members: "DAYS HOURS MICROSECONDS MILLISECONDS MINUTES NANOSECONDS SECONDS",
    },
    Statics {
        type_name: "URI",
        members: "create(",
    },
    Statics {
        type_name: "UUID",
        members: "fromString( nameUUIDFromBytes( randomUUID()",
    },
    Statics {
        type_name: "ZoneId",
        members: "getAvailableZoneIds() of( systemDefault()",
    },
    Statics {
        type_name: "ZoneOffset",
        members: "UTC of( ofHours( ofHoursMinutes(",
    },
    Statics {
        type_name: "ZonedDateTime",
        members: "from( now() of( ofInstant( parse(",
    },
];
