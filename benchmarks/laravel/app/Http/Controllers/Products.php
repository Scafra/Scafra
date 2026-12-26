<?php

namespace App\Http\Controllers;

use Illuminate\Contracts\View\View;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;

class Products
{
    public function json(string $name): JsonResponse
    {
        return response()->json(['message' => "Hello, {$name}!"]);
    }

    public function read(int $id): JsonResponse
    {
        $product = DB::selectOne('select id, name, price, stock from products where id = ?', [$id]);

        return response()->json($product ?? abort(404));
    }

    public function write(Request $request, int $id): JsonResponse
    {
        $input = $request->validate(['change' => ['required', 'integer', 'between:-100,100']]);
        $product = DB::selectOne(
            'update products set stock = stock + ? where id = ? returning id, name, price, stock',
            [$input['change'], $id],
            useReadPdo: false,
        );

        return response()->json($product ?? abort(404));
    }

    public function page(): View
    {
        return view('products', [
            'products' => DB::select('select id, name, price, stock from products order by id limit 20'),
        ]);
    }

    public function me(Request $request): JsonResponse
    {
        $user = $request->user();

        return response()->json(['name' => $user->name, 'editor' => in_array('editor', $user->roles, true)]);
    }
}
