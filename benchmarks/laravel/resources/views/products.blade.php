<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Products</title></head>
<body>
<h1>Products</h1>
<table>
<tr><th>Number</th><th>Name</th><th>Price</th></tr>
@foreach ($products as $product)
<tr><td>{{ $product->id }}</td><td>{{ $product->name }}</td><td>{{ $product->price }}</td></tr>
@endforeach
</table>
</body>
</html>
