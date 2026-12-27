//! C# の語。.NET の基本クラスライブラリにあるもの（書き方は `Package`・`Statics`）。

use super::{Package, Statics};

pub const KEYWORDS: &str = "abstract and as ascending async await base bool break by byte case \
    catch char checked class const continue decimal default delegate descending do double dynamic \
    else enum equals event explicit extension extern false file finally fixed float for foreach \
    from get global goto group if implicit in init int interface internal into is join let lock \
    long nameof namespace new nint not nuint null object on operator or orderby out override params \
    partial private protected public readonly record ref required return sbyte scoped sealed select \
    set short sizeof stackalloc static string struct switch this throw true try typeof uint ulong \
    unchecked unmanaged unsafe ushort using var virtual void volatile when where while with yield";

/// SDK の既定の設定（`ImplicitUsings`）で、書かなくても使える名前空間。
pub const IMPLICIT: &[&str] = &[
    "System",
    "System.Collections.Generic",
    "System.IO",
    "System.Linq",
    "System.Net.Http",
    "System.Threading",
    "System.Threading.Tasks",
];

/// 型を表すキーワードと、その型。
pub const TYPE_KEYWORDS: &[(&str, &str)] = &[
    ("bool", "Boolean"),
    ("byte", "Byte"),
    ("char", "Char"),
    ("decimal", "Decimal"),
    ("double", "Double"),
    ("float", "Single"),
    ("int", "Int32"),
    ("long", "Int64"),
    ("string", "String"),
];

pub const PACKAGES: &[Package] = &[
    Package {
        name: "System",
        types: "Action Activator AggregateException AppDomain ArgumentException \
            ArgumentNullException ArgumentOutOfRangeException Array ArraySegment Attribute \
            AttributeTargets BitConverter Boolean Byte Char Console ConsoleColor ConsoleKey \
            Convert DateOnly DateTime DateTimeKind DateTimeOffset DayOfWeek Decimal Delegate \
            DivideByZeroException Double Enum Environment EventArgs EventHandler Exception \
            FormatException Func GC Guid HashCode IAsyncDisposable ICloneable IComparable \
            IDisposable IEquatable IFormatProvider IFormattable IProgress Index \
            IndexOutOfRangeException Int16 Int32 Int64 IntPtr InvalidCastException \
            InvalidOperationException Lazy Math MathF Memory NotImplementedException \
            NotSupportedException NullReferenceException Nullable Object ObjectDisposedException \
            OperationCanceledException OutOfMemoryException OverflowException Predicate Progress \
            Random Range ReadOnlyMemory ReadOnlySpan Single Span String StringComparer \
            StringComparison StringSplitOptions TimeOnly TimeProvider TimeSpan TimeZoneInfo \
            TimeoutException Tuple Type UInt32 UInt64 UnauthorizedAccessException Uri ValueTuple \
            Version WeakReference",
        members: "",
    },
    Package {
        name: "System.Collections",
        types: "IEnumerable IEnumerator",
        members: "",
    },
    Package {
        name: "System.Collections.Concurrent",
        types: "BlockingCollection ConcurrentBag ConcurrentDictionary ConcurrentQueue \
            ConcurrentStack",
        members: "",
    },
    Package {
        name: "System.Collections.Generic",
        types: "Comparer Dictionary EqualityComparer HashSet IAsyncEnumerable IAsyncEnumerator \
            ICollection IComparer IDictionary IEnumerable IEnumerator IEqualityComparer IList \
            IReadOnlyCollection IReadOnlyDictionary IReadOnlyList IReadOnlySet ISet \
            KeyNotFoundException KeyValuePair LinkedList List PriorityQueue Queue \
            SortedDictionary SortedList SortedSet Stack",
        members: "",
    },
    Package {
        name: "System.Collections.Immutable",
        types: "ImmutableArray ImmutableDictionary ImmutableHashSet ImmutableList",
        members: "",
    },
    Package {
        name: "System.Collections.ObjectModel",
        types: "Collection ObservableCollection ReadOnlyCollection ReadOnlyDictionary",
        members: "",
    },
    Package {
        name: "System.ComponentModel",
        types: "CancelEventArgs INotifyPropertyChanged PropertyChangedEventArgs \
            PropertyChangedEventHandler",
        members: "",
    },
    Package {
        name: "System.Diagnostics",
        types: "Activity ActivitySource Debug Debugger Process ProcessStartInfo Stopwatch Trace \
            UnreachableException",
        members: "",
    },
    Package {
        name: "System.Globalization",
        types: "CultureInfo DateTimeStyles NumberFormatInfo NumberStyles",
        members: "",
    },
    Package {
        name: "System.IO",
        types: "BinaryReader BinaryWriter Directory DirectoryInfo DirectoryNotFoundException \
            EndOfStreamException File FileAccess FileAttributes FileInfo FileMode \
            FileNotFoundException FileShare FileStream FileSystemWatcher IOException MemoryStream \
            Path SearchOption Stream StreamReader StreamWriter StringReader StringWriter \
            TextReader TextWriter",
        members: "",
    },
    Package {
        name: "System.IO.Compression",
        types: "CompressionLevel CompressionMode GZipStream ZipArchive ZipFile",
        members: "",
    },
    Package {
        name: "System.Linq",
        types: "Enumerable IGrouping ILookup IOrderedEnumerable IQueryable Queryable",
        members: "",
    },
    Package {
        name: "System.Linq.Expressions",
        types: "Expression",
        members: "",
    },
    Package {
        name: "System.Net",
        types: "Dns HttpStatusCode IPAddress IPEndPoint WebUtility",
        members: "",
    },
    Package {
        name: "System.Net.Http",
        types: "ByteArrayContent DelegatingHandler FormUrlEncodedContent HttpClient \
            HttpClientHandler HttpContent HttpMessageHandler HttpMethod HttpRequestException \
            HttpRequestMessage HttpResponseMessage MultipartFormDataContent SocketsHttpHandler \
            StreamContent StringContent",
        members: "",
    },
    Package {
        name: "System.Net.Http.Headers",
        types: "AuthenticationHeaderValue MediaTypeHeaderValue",
        members: "",
    },
    Package {
        name: "System.Net.Http.Json",
        types: "JsonContent",
        members: "",
    },
    Package {
        name: "System.Net.Sockets",
        types: "NetworkStream Socket SocketException TcpClient TcpListener UdpClient",
        members: "",
    },
    Package {
        name: "System.Numerics",
        types: "BigInteger INumber Vector2 Vector3",
        members: "",
    },
    Package {
        name: "System.Reflection",
        types: "Assembly BindingFlags MethodInfo PropertyInfo",
        members: "",
    },
    Package {
        name: "System.Runtime.InteropServices",
        types: "Marshal OSPlatform RuntimeInformation",
        members: "",
    },
    Package {
        name: "System.Security.Cryptography",
        types: "Aes CryptographicException HMACSHA256 MD5 RandomNumberGenerator SHA256 SHA512",
        members: "",
    },
    Package {
        name: "System.Text",
        types: "Encoding Rune StringBuilder",
        members: "",
    },
    Package {
        name: "System.Text.Json",
        types: "JsonDocument JsonElement JsonException JsonNamingPolicy JsonSerializer \
            JsonSerializerDefaults JsonSerializerOptions JsonValueKind Utf8JsonWriter",
        members: "",
    },
    Package {
        name: "System.Text.Json.Nodes",
        types: "JsonArray JsonNode JsonObject JsonValue",
        members: "",
    },
    Package {
        name: "System.Text.Json.Serialization",
        types: "JsonConverter JsonIgnoreCondition JsonSerializerContext JsonStringEnumConverter",
        members: "",
    },
    Package {
        name: "System.Text.RegularExpressions",
        types: "Capture Group Match MatchCollection Regex RegexOptions",
        members: "",
    },
    Package {
        name: "System.Threading",
        types: "AutoResetEvent CancellationToken CancellationTokenSource Interlocked \
            ManualResetEventSlim Monitor Mutex PeriodicTimer ReaderWriterLockSlim Semaphore \
            SemaphoreSlim Thread ThreadLocal ThreadPool Timeout Timer Volatile",
        members: "",
    },
    Package {
        name: "System.Threading.Channels",
        types: "Channel ChannelReader ChannelWriter",
        members: "",
    },
    Package {
        name: "System.Threading.Tasks",
        types: "Parallel ParallelOptions Task TaskCanceledException TaskCompletionSource \
            TaskScheduler ValueTask",
        members: "",
    },
    Package {
        name: "System.Xml",
        types: "XmlDocument XmlNode XmlReader XmlWriter",
        members: "",
    },
    Package {
        name: "System.Xml.Linq",
        types: "XAttribute XDocument XElement XName XNamespace",
        members: "",
    },
    Package {
        name: "System.Xml.Serialization",
        types: "XmlSerializer",
        members: "",
    },
];

pub const STATICS: &[Statics] = &[
    Statics {
        type_name: "Array",
        members: "BinarySearch( Clear( ConvertAll( Copy( Empty() Exists( Fill( Find( FindAll( \
            FindIndex( ForEach( IndexOf( LastIndexOf( Resize( Reverse( Sort( TrueForAll(",
    },
    Statics {
        type_name: "ArgumentException",
        members: "ThrowIfNullOrEmpty( ThrowIfNullOrWhiteSpace(",
    },
    Statics {
        type_name: "ArgumentNullException",
        members: "ThrowIfNull(",
    },
    Statics {
        type_name: "ArgumentOutOfRangeException",
        members: "ThrowIfGreaterThan( ThrowIfLessThan( ThrowIfNegative( ThrowIfNegativeOrZero( \
            ThrowIfZero(",
    },
    Statics {
        type_name: "Assembly",
        members: "GetCallingAssembly() GetEntryAssembly() GetExecutingAssembly() Load( LoadFrom(",
    },
    Statics {
        type_name: "BitConverter",
        members: "GetBytes( IsLittleEndian ToInt32( ToInt64( ToString(",
    },
    Statics {
        type_name: "Boolean",
        members: "FalseString Parse( TrueString TryParse(",
    },
    Statics {
        type_name: "Byte",
        members: "MaxValue MinValue Parse( TryParse(",
    },
    Statics {
        type_name: "CancellationToken",
        members: "None",
    },
    Statics {
        type_name: "CancellationTokenSource",
        members: "CreateLinkedTokenSource(",
    },
    Statics {
        type_name: "Channel",
        members: "CreateBounded( CreateUnbounded()",
    },
    Statics {
        type_name: "Char",
        members: "IsAsciiDigit( IsAsciiLetter( IsControl( IsDigit( IsLetter( IsLetterOrDigit( \
            IsLower( IsNumber( IsPunctuation( IsUpper( IsWhiteSpace( MaxValue MinValue ToLower( \
            ToLowerInvariant( ToUpper( ToUpperInvariant(",
    },
    Statics {
        type_name: "Console",
        members: "BackgroundColor Beep() CancelKeyPress Clear() Error ForegroundColor In \
            InputEncoding KeyAvailable Out OutputEncoding Read() ReadKey() ReadLine() ResetColor() \
            SetCursorPosition( SetError( SetIn( SetOut( Title WindowHeight WindowWidth Write( \
            WriteLine(",
    },
    Statics {
        type_name: "Convert",
        members: "ChangeType( FromBase64String( FromHexString( ToBase64String( ToBoolean( ToByte( \
            ToChar( ToDateTime( ToDecimal( ToDouble( ToHexString( ToInt16( ToInt32( ToInt64( \
            ToSingle( ToString(",
    },
    Statics {
        type_name: "CultureInfo",
        members: "CurrentCulture CurrentUICulture DefaultThreadCurrentCulture GetCultureInfo( \
            InvariantCulture",
    },
    Statics {
        type_name: "DateOnly",
        members: "FromDateTime( FromDayNumber( MaxValue MinValue Parse( ParseExact( TryParse( \
            TryParseExact(",
    },
    Statics {
        type_name: "DateTime",
        members: "Compare( DaysInMonth( FromBinary( IsLeapYear( MaxValue MinValue Now Parse( \
            ParseExact( SpecifyKind( Today TryParse( TryParseExact( UnixEpoch UtcNow",
    },
    Statics {
        type_name: "DateTimeOffset",
        members: "FromUnixTimeMilliseconds( FromUnixTimeSeconds( MaxValue MinValue Now Parse( \
            ParseExact( TryParse( TryParseExact( UnixEpoch UtcNow",
    },
    Statics {
        type_name: "DateTimeKind",
        members: "Local Unspecified Utc",
    },
    Statics {
        type_name: "DayOfWeek",
        members: "Friday Monday Saturday Sunday Thursday Tuesday Wednesday",
    },
    Statics {
        type_name: "Debug",
        members: "Assert( Fail( Write( WriteLine(",
    },
    Statics {
        type_name: "Decimal",
        members: "Ceiling( Floor( MaxValue MinValue Parse( Round( Truncate( TryParse( Zero",
    },
    Statics {
        type_name: "Directory",
        members: "CreateDirectory( Delete( EnumerateDirectories( EnumerateFiles( Exists( \
            GetCurrentDirectory() GetDirectories( GetFiles( GetLastWriteTime( GetParent( Move( \
            SetCurrentDirectory(",
    },
    Statics {
        type_name: "Double",
        members: "Epsilon IsFinite( IsInfinity( IsNaN( MaxValue MinValue NaN NegativeInfinity \
            Parse( PositiveInfinity TryParse(",
    },
    Statics {
        type_name: "Encoding",
        members: "ASCII BigEndianUnicode Default GetEncoding( Latin1 UTF32 UTF8 Unicode",
    },
    Statics {
        type_name: "Enum",
        members: "GetName( GetNames( GetValues( IsDefined( Parse( TryParse(",
    },
    Statics {
        type_name: "Enumerable",
        members: "Empty() Range( Repeat(",
    },
    Statics {
        type_name: "Environment",
        members: "*SpecialFolder CurrentDirectory Exit( ExitCode GetCommandLineArgs() \
            GetEnvironmentVariable( GetEnvironmentVariables() GetFolderPath( MachineName NewLine \
            OSVersion ProcessId ProcessPath ProcessorCount SetEnvironmentVariable( StackTrace \
            TickCount TickCount64 UserName Version",
    },
    Statics {
        type_name: "EventArgs",
        members: "Empty",
    },
    Statics {
        type_name: "File",
        members: "AppendAllLines( AppendAllText( AppendAllTextAsync( AppendText( Copy( Create( \
            CreateText( Delete( Exists( GetAttributes( GetLastWriteTime( Move( Open( OpenRead( \
            OpenText( OpenWrite( ReadAllBytes( ReadAllBytesAsync( ReadAllLines( \
            ReadAllLinesAsync( ReadAllText( ReadAllTextAsync( ReadLines( Replace( \
            SetAttributes( WriteAllBytes( WriteAllBytesAsync( WriteAllLines( \
            WriteAllLinesAsync( WriteAllText( WriteAllTextAsync(",
    },
    Statics {
        type_name: "FileAccess",
        members: "Read ReadWrite Write",
    },
    Statics {
        type_name: "FileMode",
        members: "Append Create CreateNew Open OpenOrCreate Truncate",
    },
    Statics {
        type_name: "FileShare",
        members: "Delete Inheritable None Read ReadWrite Write",
    },
    Statics {
        type_name: "Guid",
        members: "Empty NewGuid() Parse( TryParse(",
    },
    Statics {
        type_name: "HashCode",
        members: "Combine(",
    },
    Statics {
        type_name: "HttpMethod",
        members: "Delete Get Head Options Patch Post Put",
    },
    Statics {
        type_name: "HttpStatusCode",
        members: "Accepted BadGateway BadRequest Conflict Created Forbidden Found GatewayTimeout \
            InternalServerError MethodNotAllowed NoContent NotFound NotModified OK \
            ServiceUnavailable TooManyRequests Unauthorized UnprocessableEntity",
    },
    Statics {
        type_name: "Int32",
        members: "Clamp( Max( MaxValue Min( MinValue Parse( TryParse(",
    },
    Statics {
        type_name: "Int64",
        members: "Clamp( Max( MaxValue Min( MinValue Parse( TryParse(",
    },
    Statics {
        type_name: "Interlocked",
        members: "Add( CompareExchange( Decrement( Exchange( Increment( Read(",
    },
    Statics {
        type_name: "JsonDocument",
        members: "Parse( ParseAsync(",
    },
    Statics {
        type_name: "JsonNamingPolicy",
        members: "CamelCase KebabCaseLower SnakeCaseLower",
    },
    Statics {
        type_name: "JsonNode",
        members: "Parse(",
    },
    Statics {
        type_name: "JsonSerializer",
        members: "Deserialize( DeserializeAsync( Serialize( SerializeAsync( \
            SerializeToDocument( SerializeToElement( SerializeToNode( SerializeToUtf8Bytes(",
    },
    Statics {
        type_name: "Math",
        members: "Abs( Acos( Asin( Atan( Atan2( BigMul( Cbrt( Ceiling( Clamp( Cos( DivRem( E Exp( \
            Floor( Log( Log10( Log2( Max( Min( PI Pow( Round( Sign( Sin( Sqrt( Tan( Tau Truncate(",
    },
    Statics {
        type_name: "Parallel",
        members: "For( ForEach( ForEachAsync( Invoke(",
    },
    Statics {
        type_name: "Path",
        members: "AltDirectorySeparatorChar ChangeExtension( Combine( DirectorySeparatorChar \
            GetDirectoryName( GetExtension( GetFileName( GetFileNameWithoutExtension( GetFullPath( \
            GetInvalidFileNameChars() GetRandomFileName() GetRelativePath( GetTempFileName() \
            GetTempPath() HasExtension( IsPathRooted( Join( PathSeparator",
    },
    Statics {
        type_name: "Process",
        members: "GetCurrentProcess() GetProcessById( GetProcesses() GetProcessesByName( Start(",
    },
    Statics {
        type_name: "Random",
        members: "Shared",
    },
    Statics {
        type_name: "RandomNumberGenerator",
        members: "Create() Fill( GetBytes( GetInt32(",
    },
    Statics {
        type_name: "Regex",
        members: "Escape( IsMatch( Match( Matches( Replace( Split( Unescape(",
    },
    Statics {
        type_name: "RegexOptions",
        members: "Compiled CultureInvariant ExplicitCapture IgnoreCase IgnorePatternWhitespace \
            Multiline None RightToLeft Singleline",
    },
    Statics {
        type_name: "SHA256",
        members: "Create() HashData( HashDataAsync(",
    },
    Statics {
        type_name: "SearchOption",
        members: "AllDirectories TopDirectoryOnly",
    },
    Statics {
        type_name: "Single",
        members: "Epsilon IsNaN( MaxValue MinValue NaN NegativeInfinity Parse( PositiveInfinity \
            TryParse(",
    },
    Statics {
        type_name: "Stopwatch",
        members: "Frequency GetElapsedTime( GetTimestamp() StartNew()",
    },
    Statics {
        type_name: "String",
        members: "Compare( CompareOrdinal( Concat( Empty Equals( Format( IsNullOrEmpty( \
            IsNullOrWhiteSpace( Join(",
    },
    Statics {
        type_name: "StringComparer",
        members: "CurrentCulture CurrentCultureIgnoreCase InvariantCulture \
            InvariantCultureIgnoreCase Ordinal OrdinalIgnoreCase",
    },
    Statics {
        type_name: "StringComparison",
        members: "CurrentCulture CurrentCultureIgnoreCase InvariantCulture \
            InvariantCultureIgnoreCase Ordinal OrdinalIgnoreCase",
    },
    Statics {
        type_name: "StringSplitOptions",
        members: "None RemoveEmptyEntries TrimEntries",
    },
    Statics {
        type_name: "Task",
        members: "CompletedTask Delay( Factory FromCanceled( FromException( FromResult( Run( \
            WaitAll( WaitAny( WhenAll( WhenAny( Yield()",
    },
    Statics {
        type_name: "Thread",
        members: "CurrentThread Sleep( Yield()",
    },
    Statics {
        type_name: "TimeOnly",
        members: "FromDateTime( FromTimeSpan( MaxValue MinValue Parse( ParseExact( TryParse(",
    },
    Statics {
        type_name: "TimeSpan",
        members: "FromDays( FromHours( FromMilliseconds( FromMinutes( FromSeconds( FromTicks( \
            MaxValue MinValue Parse( TryParse( Zero",
    },
    Statics {
        type_name: "TimeZoneInfo",
        members: "ConvertTime( ConvertTimeBySystemTimeZoneId( ConvertTimeFromUtc( \
            ConvertTimeToUtc( FindSystemTimeZoneById( GetSystemTimeZones() Local Utc",
    },
    Statics {
        type_name: "Timeout",
        members: "Infinite InfiniteTimeSpan",
    },
    Statics {
        type_name: "Uri",
        members: "EscapeDataString( IsWellFormedUriString( TryCreate( UnescapeDataString(",
    },
    Statics {
        type_name: "ValueTask",
        members: "CompletedTask FromCanceled( FromException( FromResult(",
    },
    Statics {
        type_name: "XDocument",
        members: "Load( LoadAsync( Parse(",
    },
    Statics {
        type_name: "XElement",
        members: "Load( LoadAsync( Parse(",
    },
];
